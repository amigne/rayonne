//! Articles of newspapers and magazines, listed by the people who edit them. Their
//! authors are only theirs, and not those of the issue.

use serde::{Deserialize, Serialize};
use sqlx::PgConnection;
use uuid::Uuid;

use crate::error::AppError;
use crate::routes::edit::clean_list;
use crate::text::without_nul;

const MAX_ARTICLES: usize = 1000;
const MAX_AUTHORS: usize = 50;
const MAX_CHARS: usize = 500;
const MAX_PAGE: i32 = 100_000;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, sqlx::FromRow)]
#[serde(deny_unknown_fields)]
pub struct Article {
    pub title: String,
    #[serde(default)]
    pub authors: Vec<String>,
    #[serde(default)]
    pub section: Option<String>,
    /// First page, in the file, from 1.
    #[serde(default)]
    pub page: Option<i32>,
}

/// Tidies the articles up, or tells what is wrong with them.
pub fn check(articles: Vec<Article>) -> Result<Vec<Article>, AppError> {
    let invalid = |why: &str| AppError::rejected("articles_invalid", why);
    if articles.len() > MAX_ARTICLES {
        return Err(invalid("too many articles"));
    }
    let long = |text: &str| text.chars().count() > MAX_CHARS;
    let mut checked = Vec::with_capacity(articles.len());
    for article in articles {
        let line = |text: &str| {
            let words: Vec<_> = text.split_whitespace().collect();
            let mut line = words.join(" ");
            without_nul(&mut line);
            line
        };
        let mut authors = article.authors;
        authors.iter_mut().for_each(without_nul);
        let article = Article {
            title: line(&article.title),
            authors: clean_list(&authors),
            section: article.section.map(|s| line(&s)).filter(|s| !s.is_empty()),
            page: article.page,
        };
        if article.title.is_empty() {
            let why = "an article needs a title";
            return Err(AppError::rejected("article_title_needed", why));
        }
        let mut texts = article.authors.iter().chain(&article.section);
        if long(&article.title) || texts.any(|text| long(text)) {
            return Err(invalid("a text is too long"));
        }
        if article.authors.len() > MAX_AUTHORS {
            return Err(invalid("too many authors"));
        }
        if article.page.is_some_and(|p| !(1..=MAX_PAGE).contains(&p)) {
            return Err(invalid("not a page"));
        }
        checked.push(article);
    }
    Ok(checked)
}

/// Replaces the articles of an issue. They come from [`check`].
pub async fn store(db: &mut PgConnection, book: Uuid, articles: &[Article]) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM articles WHERE book_id = $1")
        .bind(book)
        .execute(&mut *db)
        .await?;
    if articles.is_empty() {
        return Ok(());
    }
    sqlx::query(
        "INSERT INTO articles (book_id, position, title, authors, section, page) \
         SELECT $1, a.position - 1, a.article->>'title', \
         ARRAY(SELECT jsonb_array_elements_text(a.article->'authors')), \
         a.article->>'section', (a.article->>'page')::int \
         FROM jsonb_array_elements($2) WITH ORDINALITY AS a (article, position)",
    )
    .bind(book)
    .bind(sqlx::types::Json(articles))
    .execute(&mut *db)
    .await?;
    Ok(())
}

/// One article per line, for people to read them in Calibre.
pub fn to_calibre(articles: &[Article]) -> String {
    let lines = articles.iter().map(|article| {
        let mut line = serde_json::to_value(article).unwrap_or_default();
        if let Some(fields) = line.as_object_mut() {
            fields.retain(|_, value| !value.is_null() && *value != serde_json::json!([]));
        }
        line.to_string()
    });
    format!("[\n{}\n]", lines.collect::<Vec<_>>().join(",\n"))
}

/// What [`to_calibre`] wrote, unless someone made it unreadable since.
pub fn from_calibre(text: &str) -> Vec<Article> {
    let articles = serde_json::from_str(text).ok();
    articles
        .and_then(|articles| check(articles).ok())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn article(title: &str) -> Article {
        Article {
            title: title.into(),
            authors: vec!["Ada, B".into(), "Bob \"B\"".into()],
            section: Some("Sport".into()),
            page: Some(12),
        }
    }

    #[test]
    fn calibre_gives_back_what_it_got() {
        let bare = Article {
            authors: Vec::new(),
            section: None,
            page: None,
            ..article("<Bare>")
        };
        let articles = [article("One"), bare];
        let text = to_calibre(&articles);
        assert_eq!(text.lines().count(), 4);
        assert!(text.contains("\n{\"title\":\"<Bare>\"}\n"), "{text}");
        assert_eq!(from_calibre(&text), articles);
        // PostgreSQL does not take this character.
        let text =
            r#"[{"title": "a\u0000b", "authors": ["\u0000", "c\u0000"], "section": "\u0000"}]"#;
        let read = &from_calibre(text)[0];
        assert_eq!((&*read.title, &read.section), ("ab", &None));
        assert_eq!(read.authors, ["c"]);
        for wrong in [
            "",
            "[",
            "<p>[]</p>",
            r#"[{"title": ""}]"#,
            r#"[{"name": "x"}]"#,
        ] {
            assert!(from_calibre(wrong).is_empty());
        }
    }

    #[test]
    fn articles_are_checked() {
        let messy = Article {
            title: " A \n title ".into(),
            authors: vec![" Ada ".into(), "".into(), "Ada".into()],
            section: Some(" ".into()),
            page: None,
        };
        let clean = &check(vec![messy]).unwrap()[0];
        assert_eq!(clean.title, "A title");
        assert_eq!((clean.authors.len(), &clean.section), (1, &None));
        for wrong in [
            vec![article(" ")],
            vec![article(&"x".repeat(MAX_CHARS + 1))],
            vec![Article {
                page: Some(0),
                ..article("x")
            }],
            vec![article("x"); MAX_ARTICLES + 1],
        ] {
            assert!(check(wrong).is_err());
        }
    }
}
