//! The text of the files, as it is searched.

use sqlx::types::Json;
use sqlx::PgConnection;
use uuid::Uuid;

use crate::scans;
use crate::text::Passage;

/// The language of the search for a book: that of its record, or else that of its text.
async fn language(db: &mut PgConnection, book: Uuid, passages: &[Passage]) -> sqlx::Result<String> {
    let told: Option<String> = sqlx::query_scalar(
        "SELECT l.code FROM book_languages bl JOIN languages l ON l.id = bl.language_id \
         WHERE bl.book_id = $1 ORDER BY bl.position LIMIT 1",
    )
    .bind(book)
    .fetch_optional(&mut *db)
    .await?;
    let code = told.or_else(|| detect_language(passages).map(String::from));
    sqlx::query_scalar("SELECT search_language($1)")
        .bind(code)
        .fetch_one(db)
        .await
}

/// Language code of a book whose metadata has none, from the middle of its text.
fn detect_language(passages: &[Passage]) -> Option<&'static str> {
    let middle = passages.len() / 2;
    let sample: String = passages[middle..]
        .iter()
        .take(3)
        .map(|p| p.text.as_str())
        .collect();
    let info = whatlang::detect(&sample)?;
    info.is_reliable().then(|| info.lang().code())
}

/// Writes the text of a file, with that of its pages that were read from images. The
/// caller holds its row in `book_formats`.
pub async fn write(
    db: &mut PgConnection,
    book: Uuid,
    format: &str,
    passages: Vec<Passage>,
) -> sqlx::Result<()> {
    let passages = scans::merge(db, book, format, passages).await?;
    let language = language(db, book, &passages).await?;
    let old: Vec<String> = sqlx::query_scalar(
        "SELECT content FROM passages WHERE book_id = $1 AND format = $2 ORDER BY position",
    )
    .bind(book)
    .bind(format)
    .fetch_all(&mut *db)
    .await?;
    // Vectors take long to compute: keep them if only the language changed.
    let same = old.iter().eq(passages.iter().map(|p| &p.text));
    sqlx::query(
        "UPDATE book_formats SET text_language = $3, \
         vectors_key = CASE WHEN $4 THEN vectors_key END, \
         vectors_error = CASE WHEN $4 THEN vectors_error END \
         WHERE book_id = $1 AND format = $2",
    )
    .bind(book)
    .bind(format)
    .bind(&language)
    .bind(same)
    .execute(&mut *db)
    .await?;
    let locations: Vec<String> = passages.iter().map(|p| p.location.to_string()).collect();
    let recognised: Vec<bool> = passages.iter().map(|p| p.recognised).collect();
    if same {
        sqlx::query(
            // The same text can be at other places of another file.
            "UPDATE passages p SET tsv = search_vector($3, p.content), \
             location = n.location::jsonb, recognised = n.recognised \
             FROM unnest($4::text[], $5::bool[]) WITH ORDINALITY \
             AS n (location, recognised, position) \
             WHERE p.book_id = $1 AND p.format = $2 AND p.position = n.position - 1",
        )
        .bind(book)
        .bind(format)
        .bind(&language)
        .bind(locations)
        .bind(recognised)
        .execute(db)
        .await?;
        return Ok(());
    }
    sqlx::query("DELETE FROM passages WHERE book_id = $1 AND format = $2")
        .bind(book)
        .bind(format)
        .execute(&mut *db)
        .await?;
    let texts: Vec<String> = passages.into_iter().map(|p| p.text).collect();
    sqlx::query(
        "INSERT INTO passages (book_id, format, position, location, content, recognised, tsv) \
         SELECT $1, $2, p.position - 1, p.location::jsonb, p.content, p.recognised, \
         search_vector($3, p.content) \
         FROM unnest($4::text[], $5::text[], $6::bool[]) WITH ORDINALITY \
         AS p (location, content, recognised, position)",
    )
    .bind(book)
    .bind(format)
    .bind(&language)
    .bind(locations)
    .bind(texts)
    .bind(recognised)
    .execute(db)
    .await?;
    Ok(())
}

/// Adds the pages that were read since the text was written.
pub async fn refresh(db: &mut PgConnection, book: Uuid, format: &str) -> sqlx::Result<()> {
    let own: Vec<(Json<serde_json::Value>, String)> = sqlx::query_as(
        "SELECT location, content FROM passages \
         WHERE book_id = $1 AND format = $2 AND NOT recognised ORDER BY position",
    )
    .bind(book)
    .bind(format)
    .fetch_all(&mut *db)
    .await?;
    let own = own.into_iter().map(|(location, text)| Passage {
        location: location.0,
        text,
        recognised: false,
    });
    write(db, book, format, own.collect()).await
}
