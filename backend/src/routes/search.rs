//! Search by words and by meaning, state of the index, and similar books.

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use axum::extract::{Path, Query, State};
use axum::routing::get;
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::types::Json as Jsonb;
use sqlx::QueryBuilder;
use unicode_normalization::UnicodeNormalization;
use uuid::Uuid;

use super::books::book_library;
use super::AppState;
use crate::auth::{self, share::Who, AuthUser};
use crate::embed::{self, Embedder};
use crate::error::AppError;
use crate::excerpt;
use crate::filters::Scope;
use crate::issues::{ISSUE, PERIODICAL};
use crate::kind::Kind;
use crate::ratelimit::TokenRate;
use crate::reading_copies;
use crate::text::visible_chars;
use crate::vectors;
use crate::words::{self, Turn, Words};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/libraries/:id/index", get(index_state).post(index_library))
        .route("/libraries/:id/search", get(search))
        .route("/search", get(search))
        .route("/books/:id/similar", get(similar))
}

#[derive(sqlx::FromRow)]
struct IndexCounts {
    books: i64,
    books_done: i64,
    files: i64,
    texts_done: i64,
    vectors_done: i64,
    failures: i64,
    copies: i64,
    copies_size: i64,
}

/// Progress and problems of the background work on a library.
async fn index_state(
    State(state): State<AppState>,
    user: AuthUser,
    Path(library_id): Path<Uuid>,
) -> Result<Json<Value>, AppError> {
    auth::ensure_library_admin(&state.pool, &user, library_id).await?;
    let counts: IndexCounts = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT \
           (SELECT count(*) FROM books WHERE library_id = $1 AND deleted_at IS NULL) AS books, \
           (SELECT count(*) FROM books b JOIN book_embeddings e ON e.book_id = b.id \
            WHERE b.library_id = $1 AND b.deleted_at IS NULL) AS books_done, \
           count(*) AS files, \
           count(*) FILTER (WHERE f.text_key = f.object_key) AS texts_done, \
           count(*) FILTER (WHERE f.text_key = f.object_key \
             AND (f.vectors_key = f.text_key OR f.text_error IS NOT NULL)) AS vectors_done, \
           count(*) FILTER (WHERE f.text_error IS NOT NULL OR f.vectors_error IS NOT NULL) \
             + (SELECT count(*) FROM books b JOIN book_embeddings e ON e.book_id = b.id \
                WHERE b.library_id = $1 AND b.deleted_at IS NULL AND e.error IS NOT NULL) \
             AS failures, \
           count(r.object_key) AS copies, COALESCE(sum(r.size), 0)::bigint AS copies_size \
         FROM book_formats f JOIN books b ON b.id = f.book_id \
         LEFT JOIN reading_copies r ON r.book_id = f.book_id AND r.format = f.format \
         WHERE b.library_id = $1 AND b.deleted_at IS NULL AND f.object_key IS NOT NULL \
         AND f.format IN {}",
        reading_copies::with_text(),
    )))
    .bind(library_id)
    .fetch_one(&state.pool)
    .await?;
    // Those of the vector of a whole book have no format. The logs have the details.
    let failures: Vec<(Uuid, String, Option<String>, bool)> = sqlx::query_as(
        "SELECT b.id, b.title, f.format, f.text_error IS NOT NULL \
         FROM book_formats f JOIN books b ON b.id = f.book_id \
         WHERE b.library_id = $1 AND b.deleted_at IS NULL \
         AND (f.text_error IS NOT NULL OR f.vectors_error IS NOT NULL) \
         UNION ALL SELECT b.id, b.title, NULL, false \
         FROM book_embeddings e JOIN books b ON b.id = e.book_id \
         WHERE b.library_id = $1 AND b.deleted_at IS NULL AND e.error IS NOT NULL \
         ORDER BY title, format LIMIT 100",
    )
    .bind(library_id)
    .fetch_all(&state.pool)
    .await?;
    let error: Option<String> = sqlx::query_scalar("SELECT error FROM embedding_space")
        .fetch_one(&state.pool)
        .await?;
    let embedder = Embedder::resolve(&state.settings).await?;

    let failures: Vec<Value> = failures
        .into_iter()
        .map(|(id, title, format, unread)| {
            let reason = if unread { "text" } else { "meaning" };
            json!({ "id": id, "title": title, "format": format, "reason": reason })
        })
        .collect();
    Ok(Json(json!({
        "model": embedder.as_ref().map(|e| &e.model),
        "dimensions": embedder.as_ref().map(|e| e.dimensions),
        // Passages are only given to a local model.
        "passages": embedder.as_ref().is_some_and(Embedder::is_local),
        "error": embedder.as_ref().and(error),
        "books": { "done": counts.books_done, "total": counts.books },
        // Versions for reading of the files for Kindle, and the space that they take.
        "copies": { "files": counts.copies, "size": counts.copies_size },
        "texts": { "done": counts.texts_done, "total": counts.files },
        "vectors": { "done": counts.vectors_done, "total": counts.files },
        "failure_count": counts.failures,
        "failures": failures,
    })))
}

#[derive(Deserialize)]
struct IndexRequest {
    /// Start from scratch, instead of trying again what failed.
    #[serde(default)]
    all: bool,
}

/// Of each library: three at once, then one every eight hours.
static WHOLE_INDEXINGS: LazyLock<TokenRate> =
    LazyLock::new(|| TokenRate::of(3.0, Duration::from_secs(24 * 3600)));

/// Queues the books and files that failed, or the whole library.
async fn index_library(
    State(state): State<AppState>,
    user: AuthUser,
    Path(library_id): Path<Uuid>,
    Json(request): Json<IndexRequest>,
) -> Result<Json<Value>, AppError> {
    auth::ensure_library_admin(&state.pool, &user, library_id).await?;
    if request.all {
        // The administrator of the server can pay for each vector.
        let rate = WHOLE_INDEXINGS.spend(&library_id.to_string());
        rate.map_err(AppError::TooFast)?;
    }
    let mut tx = state.pool.begin().await?;
    sqlx::query(
        "DELETE FROM book_embeddings e USING books b \
         WHERE b.id = e.book_id AND b.library_id = $1 AND ($2 OR e.error IS NOT NULL)",
    )
    .bind(library_id)
    .bind(request.all)
    .execute(&mut *tx)
    .await?;
    // A file for Kindle that could not be read is opened again.
    sqlx::query(
        "DELETE FROM reading_copies r USING books b WHERE b.id = r.book_id \
         AND b.library_id = $1 AND r.reason = 'failed'",
    )
    .bind(library_id)
    .execute(&mut *tx)
    .await?;
    // Locks the files first, like the background work. What was looked for in a file whose text
    // could not be read was not found either, except the pages of a scan that were read since.
    sqlx::query(
        "UPDATE book_formats f SET vectors_key = NULL, vectors_error = NULL, text_error = NULL, \
         contents_key = CASE WHEN $2 THEN NULL ELSE f.contents_key END, \
         text_key = CASE WHEN $2 OR f.text_error IS NOT NULL THEN NULL ELSE f.text_key END, \
         isbn_key = CASE WHEN f.text_error IS NOT NULL THEN NULL ELSE f.isbn_key END, \
         pages_key = CASE WHEN f.text_error IS NOT NULL THEN NULL ELSE f.pages_key END, \
         scan_key = CASE WHEN f.text_error IS NOT NULL AND NOT EXISTS ( \
           SELECT FROM scans s WHERE s.book_id = f.book_id AND s.format = f.format) \
           THEN NULL ELSE f.scan_key END \
         FROM books b WHERE b.id = f.book_id AND b.library_id = $1 \
         AND ($2 OR f.text_error IS NOT NULL OR f.vectors_error IS NOT NULL)",
    )
    .bind(library_id)
    .bind(request.all)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "DELETE FROM passage_embeddings e USING books b \
         WHERE b.id = e.book_id AND b.library_id = $1 AND ($2 OR e.embedding IS NULL)",
    )
    .bind(library_id)
    .bind(request.all)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Json(json!({ "ok": true })))
}

type Similar = (
    Uuid,
    Kind,
    String,
    Vec<String>,
    bool,
    Option<Jsonb<Value>>,
    f64,
);

fn to_results(rows: Vec<Similar>) -> Vec<Value> {
    rows.into_iter()
        .map(|(id, kind, title, authors, has_cover, issue, dist)| {
            json!({
                "id": id,
                "type": kind,
                "title": title,
                "authors": authors,
                "has_cover": has_cover,
                "issue": issue,
                "score": 1.0 - dist,
            })
        })
        .collect()
}

#[derive(Deserialize)]
struct SearchQuery {
    q: String,
    limit: Option<i64>,
}

/// Excerpts per book.
const EXCERPTS: usize = 3;
/// Passages compared by meaning.
const NEAR_PASSAGES: i64 = 100;
/// Cosine similarity from which a text has something to do with the query. There
/// is always a nearest text, even for a query about nothing in the library.
/// Measured with voyage-4-nano: see docs/search.md.
const MIN_SIMILARITY: f64 = 0.3;
/// How long to wait for the search by meaning before doing without.
const MEANING_TIMEOUT: Duration = Duration::from_secs(3);
/// Searches that take longer are reported in the log.
const SLOW: Duration = Duration::from_secs(1);

/// Results of one way of searching, best first.
#[derive(Default)]
struct Ranking {
    books: Vec<Uuid>,
    /// Books whose title, authors or series contain the whole query.
    named: HashSet<Uuid>,
    passages: Vec<Hit>,
}

#[derive(Clone, sqlx::FromRow)]
struct Hit {
    book_id: Uuid,
    format: String,
    position: i32,
    location: String,
    content: String,
    /// Search language of the book.
    language: String,
}

/// Points of the result at `rank`: the first ones of each ranking matter most
/// (reciprocal rank fusion).
fn points(rank: usize) -> f64 {
    1.0 / (60 + rank) as f64
}

/// Books that contain the words of the query or something of the same meaning,
/// with the passages that show it.
async fn search(
    State(state): State<AppState>,
    scope: Scope,
    Query(sq): Query<SearchQuery>,
) -> Result<Json<Value>, AppError> {
    let limit = sq.limit.unwrap_or(20);
    let (results, meaning) = find(&state, &scope, &sq.q, limit).await?;
    Ok(Json(json!({ "results": results, "meaning": meaning })))
}

/// What the search finds, best first, and whether it also went by meaning.
pub async fn find(
    state: &AppState,
    scope: &Scope,
    query: &str,
    limit: i64,
) -> Result<(Vec<Value>, &'static str), AppError> {
    let limit = limit.clamp(1, 100);
    // As in the texts, whatever the keyboard: words are compared to highlight them too.
    let query: String = query.trim().nfc().collect();
    let query = query.as_str();
    if query.is_empty() {
        return Ok((Vec::new(), "off"));
    }
    words::check(query)?;
    let topic = without_exclusions(query);
    // Quotes ask for these very words.
    let embedder = if query.contains('"') || topic.is_empty() {
        None
    } else {
        Embedder::resolve(&state.settings).await?
    };

    let start = Instant::now();
    let (words, meaning) = tokio::join!(
        async {
            let (own, all, text) = (state.clone(), scope.clone(), query.to_string());
            let search = async move { by_words(&own, &all, &text, limit).await };
            let words = match Turn::take(scope.person).await {
                Ok(turn) => turn.run(search).await,
                Err(busy) => Err(busy),
            };
            (words, start.elapsed())
        },
        async {
            let embedder = embedder?;
            let search = async {
                let vector = embed::to_pg(&embedder.query(&topic).await?);
                let (state, all) = (state.clone(), scope.clone());
                let turn = Turn::take(scope.person).await?;
                let search =
                    async move { by_meaning(&state, &all, &embedder, vector, limit).await };
                turn.run(search).await
            };
            let ranking = match tokio::time::timeout(MEANING_TIMEOUT, search).await {
                Ok(Ok(ranking)) => Some(ranking),
                Ok(Err(e)) => {
                    tracing::warn!(error = ?e, "search by meaning");
                    None
                }
                Err(_) => {
                    tracing::warn!("search by meaning: no answer in time");
                    None
                }
            };
            Some((ranking, start.elapsed()))
        }
    );
    let (words, words_time) = words;
    let words = words?;
    let meaning_time = meaning.as_ref().map(|(_, time)| time.as_millis() as u64);
    let (meaning, state_of_meaning) = match meaning {
        None => (Ranking::default(), "off"),
        Some((None, _)) => (Ranking::default(), "failed"),
        Some((Some(ranking), _)) => (ranking, "on"),
    };

    let mut scores: HashMap<Uuid, f64> = HashMap::new();
    for ranking in [&words, &meaning] {
        for (rank, book) in ranking.books.iter().enumerate() {
            *scores.entry(*book).or_default() += points(rank);
        }
    }
    let mut books: Vec<Uuid> = scores.keys().copied().collect();
    books.sort_by(|a, b| {
        let named = |book| words.named.contains(book);
        let by_name = named(b).cmp(&named(a));
        by_name.then(scores[b].total_cmp(&scores[a])).then(a.cmp(b))
    });
    books.truncate(limit as usize);
    let results = present(state, scope.person, &books, &topic, &words, &meaning).await?;

    // The query itself is private and stays out of the log.
    let total = start.elapsed();
    let (words_ms, total_ms) = (words_time.as_millis() as u64, total.as_millis() as u64);
    let meaning_ms = meaning_time;
    let libraries = &scope.libraries;
    if total >= SLOW {
        tracing::warn!(?libraries, words_ms, meaning_ms, total_ms, "slow search");
    } else {
        tracing::debug!(?libraries, words_ms, meaning_ms, total_ms, "search");
    }
    Ok((results, state_of_meaning))
}

/// The query without the words that the results must not have (`-word`).
fn without_exclusions(query: &str) -> String {
    let words: Vec<&str> = query
        .split_whitespace()
        .filter(|word| !word.starts_with('-'))
        .collect();
    words.join(" ")
}

async fn by_words(
    state: &AppState,
    scope: &Scope,
    query: &str,
    limit: i64,
) -> Result<Ranking, AppError> {
    let words = Words::new(&state.pool, query).await?;
    let mut tx = state.pool.begin().await?;
    words::set_limits(&mut tx).await?;
    let mut select = words.select(
        &scope.libraries,
        "SELECT m.book_id, s.names LIKE search_fold(lower($3)) \
         FROM matches m JOIN books b ON b.id = m.book_id \
         JOIN book_search s ON s.book_id = m.book_id WHERE ",
    )?;
    scope.push(&mut select);
    select.push(" ORDER BY m.score DESC, b.title, b.id LIMIT ");
    select.push_bind(limit);
    let books = select.build_query_as().fetch_all(&mut *tx).await;
    let books: Vec<(Uuid, bool)> = books.map_err(words::error)?;
    let ids: Vec<Uuid> = books.iter().map(|(id, _)| *id).collect();
    let passages = sqlx::query_as(
        // OFFSET 0 makes PostgreSQL read the passages of each book, instead of
        // going through all those of the index that have the words.
        "SELECT x.book_id, x.format, x.position, x.location, x.content, x.language \
         FROM unnest($1::uuid[]) AS b (id) CROSS JOIN LATERAL ( \
           SELECT p.*, ts_rank(p.tsv, p.query) \
             + (p.tsv @@ search_query(p.language, $2))::int AS rank \
           FROM ( \
             SELECT p.book_id, p.format, p.position, p.location::text AS location, p.content, \
               p.tsv, f.text_language AS language, search_query_main(f.text_language, $2) AS query \
             FROM book_formats f \
             JOIN passages p ON p.book_id = f.book_id AND p.format = f.format \
             WHERE f.book_id = b.id AND f.text_language IS NOT NULL OFFSET 0 \
           ) p WHERE p.tsv @@ p.query ORDER BY rank DESC, p.format, p.position LIMIT $3) x",
    )
    .bind(&ids)
    .bind(&words.text)
    .bind(EXCERPTS as i64)
    .fetch_all(&mut *tx)
    .await
    .map_err(words::error)?;
    tx.commit().await?;
    let named = books.iter().filter(|(_, named)| *named);
    Ok(Ranking {
        named: named.map(|(id, _)| *id).collect(),
        books: ids,
        passages,
    })
}

async fn by_meaning(
    state: &AppState,
    scope: &Scope,
    embedder: &Embedder,
    vector: String,
    limit: i64,
) -> Result<Ranking, AppError> {
    let mut tx = state.pool.begin().await?;
    if !vectors::hold_space(&mut tx, embedder).await? {
        // The model was just changed: there are no vectors to compare with yet.
        return Ok(Ranking::default());
    }
    // Go on through the index until enough passages of this library are found.
    sqlx::query(
        "SELECT set_config('hnsw.iterative_scan', 'relaxed_order', true), \
         set_config('hnsw.ef_search', '200', true), \
         set_config('statement_timeout', '5s', true)",
    )
    .execute(&mut *tx)
    .await?;
    let mut query = QueryBuilder::new("SELECT e.book_id, e.embedding <=> ");
    query.push_bind(&vector).push(
        "::halfvec AS dist \
         FROM book_embeddings e JOIN books b ON b.id = e.book_id \
         WHERE e.embedding IS NOT NULL AND ",
    );
    scope.push(&mut query);
    query.push(" ORDER BY e.embedding <=> ").push_bind(&vector);
    query.push("::halfvec LIMIT ").push_bind(limit);
    let mut near: Vec<(Uuid, f64)> = query.build_query_as().fetch_all(&mut *tx).await?;

    let mut query = QueryBuilder::new("SELECT e.book_id, e.format, e.position, e.embedding <=> ");
    query.push_bind(&vector).push(
        "::halfvec AS dist \
         FROM passage_embeddings e JOIN books b ON b.id = e.book_id \
         WHERE e.embedding IS NOT NULL AND ",
    );
    scope.push(&mut query);
    query.push(" ORDER BY e.embedding <=> ").push_bind(&vector);
    query.push("::halfvec LIMIT ").push_bind(NEAR_PASSAGES);
    let positions: Vec<(Uuid, String, i32, f64)> =
        query.build_query_as().fetch_all(&mut *tx).await?;
    let positions: Vec<_> = positions
        .into_iter()
        .filter(|p| 1.0 - p.3 >= MIN_SIMILARITY)
        .collect();
    let passages = sqlx::query_as(
        "SELECT p.book_id, p.format, p.position, p.location::text AS location, p.content, \
           COALESCE(f.text_language, 'simple') AS language \
         FROM unnest($1::uuid[], $2::text[], $3::int[], $4::float8[]) \
           AS n (book_id, format, position, dist) \
         JOIN passages p USING (book_id, format, position) \
         JOIN book_formats f USING (book_id, format) ORDER BY n.dist",
    )
    .bind(positions.iter().map(|p| p.0).collect::<Vec<_>>())
    .bind(positions.iter().map(|p| p.1.clone()).collect::<Vec<_>>())
    .bind(positions.iter().map(|p| p.2).collect::<Vec<_>>())
    .bind(positions.iter().map(|p| p.3).collect::<Vec<_>>())
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;

    // A book is as close as its closest text.
    near.retain(|(_, distance)| 1.0 - distance >= MIN_SIMILARITY);
    near.extend(positions.iter().map(|p| (p.0, p.3)));
    near.sort_by(|a, b| a.1.total_cmp(&b.1));
    let mut seen = HashSet::new();
    let mut books: Vec<Uuid> = near.into_iter().map(|(book, _)| book).collect();
    books.retain(|book| seen.insert(*book));
    books.truncate(limit as usize);
    Ok(Ranking {
        books,
        named: HashSet::new(),
        passages,
    })
}

/// Best passages of a book according to both rankings. They all come from the
/// same file, since a book in two formats would show everything twice.
fn best_passages(book: Uuid, rankings: [&Ranking; 2]) -> Vec<&Hit> {
    let mut hits: Vec<(&Hit, f64)> = Vec::new();
    for ranking in rankings {
        let passages = ranking.passages.iter().filter(|hit| hit.book_id == book);
        for (rank, hit) in passages.enumerate() {
            let same =
                |(h, _): &&mut (&Hit, f64)| (h.position, &h.format) == (hit.position, &hit.format);
            match hits.iter_mut().find(same) {
                Some((_, score)) => *score += points(rank),
                None => hits.push((hit, points(rank))),
            }
        }
    }
    hits.sort_by(|a, b| b.1.total_cmp(&a.1));
    let mut hits: Vec<&Hit> = hits.into_iter().map(|(hit, _)| hit).collect();
    if let Some(format) = hits.first().map(|hit| &hit.format) {
        hits.retain(|hit| hit.format == *format);
    }
    hits.truncate(EXCERPTS);
    hits
}

async fn present(
    state: &AppState,
    person: Who,
    books: &[Uuid],
    query: &str,
    words: &Ranking,
    meaning: &Ranking,
) -> Result<Vec<Value>, AppError> {
    type Details = (
        Uuid,
        Uuid,
        Kind,
        String,
        Vec<String>,
        bool,
        Option<Jsonb<Value>>,
    );
    let details: Vec<Details> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT b.id, b.library_id, b.kind, b.title, \
         ARRAY(SELECT a.name FROM book_authors ba JOIN authors a ON a.id = ba.author_id \
               WHERE ba.book_id = b.id AND ba.main \
         AND b.kind NOT IN ('newspaper', 'magazine') ORDER BY ba.position LIMIT 50), b.has_cover, CASE WHEN {PERIODICAL} THEN {ISSUE} END \
         FROM books b WHERE b.id = ANY($1) ORDER BY array_position($1, b.id)"
    )))
    .bind(books)
    .fetch_all(&state.pool)
    .await?;
    let passages: Vec<Vec<&Hit>> = details
        .iter()
        .map(|(book, ..)| best_passages(*book, [words, meaning]))
        .collect();

    // Which words of these passages are forms of the words searched for.
    let mut vocabulary: HashMap<&str, HashSet<String>> = HashMap::new();
    for hit in passages.iter().flatten() {
        let words = vocabulary.entry(&hit.language).or_default();
        words.extend(excerpt::words(&hit.content));
    }
    let mut found: HashMap<&str, HashSet<String>> = HashMap::new();
    for (language, words) in vocabulary {
        let words: Vec<String> = words.into_iter().collect();
        let matching: Vec<String> = sqlx::query_scalar(
            "SELECT w.word FROM (SELECT search_words($1, $2) AS stems) q, unnest($3::text[]) AS w (word) \
             WHERE tsvector_to_array(search_vector($1, w.word)) && q.stems",
        )
        .bind(language)
        .bind(query)
        .bind(words)
        .fetch_all(&state.pool)
        .await?;
        found.insert(language, matching.into_iter().collect());
    }

    let mut articles = {
        let (state, books, query) = (state.clone(), books.to_vec(), query.to_string());
        let search = async move { matching_articles(&state, &books, &query).await };
        let found = match Turn::take(person).await {
            Ok(turn) => turn.run(search).await,
            Err(busy) => Err(busy),
        };
        // The results are known: they are shown without what explains them.
        found.unwrap_or_else(|e| {
            tracing::warn!(error = ?e, "articles of a search");
            HashMap::new()
        })
    };
    let results = details.into_iter().zip(passages);
    Ok(results
        .map(
            |((id, library_id, kind, title, authors, has_cover, issue), passages)| {
                let passages: Vec<Value> = passages
                    .into_iter()
                    .map(|hit| show(hit, &found[hit.language.as_str()]))
                    .collect();
                json!({
                    "id": id,
                    "library_id": library_id,
                    "type": kind,
                    "title": title,
                    "authors": authors,
                    "has_cover": has_cover,
                    "issue": issue,
                    "articles": articles.remove(&id).unwrap_or_default(),
                    "passages": passages,
                })
            },
        )
        .collect())
}

/// Articles of each issue that explain why it was found, in their order.
async fn matching_articles(
    state: &AppState,
    books: &[Uuid],
    query: &str,
) -> Result<HashMap<Uuid, Vec<Value>>, AppError> {
    let mut tx = state.pool.begin().await?;
    words::set_limits(&mut tx).await?;
    let found = sqlx::query_as(
        "SELECT id, article FROM (SELECT b.id, \
         row_number() OVER (PARTITION BY b.id ORDER BY a.position) AS place, jsonb_build_object('title', a.title, 'authors', a.authors, \
           'section', a.section, 'page', a.page, 'format', ( \
             SELECT f.format FROM book_formats f WHERE f.book_id = b.id \
             AND f.object_key IS NOT NULL AND f.format IN ('PDF', 'CBZ', 'CBR') \
             ORDER BY f.format = 'PDF' DESC, f.format DESC LIMIT 1)) AS article \
         FROM books b JOIN book_search s ON s.book_id = b.id CROSS JOIN LATERAL ( \
           SELECT a.*, concat_ws(' ', a.title, array_to_string(a.authors, ' ')) AS text \
           FROM articles a WHERE a.book_id = b.id \
         ) a \
         WHERE b.id = ANY($1) AND b.kind IN ('newspaper', 'magazine') AND ( \
           search_fold(lower(a.text)) LIKE search_fold(lower($3)) \
           OR search_fold(lower($2)) <% search_fold(lower(a.text)) \
           OR search_vector(s.language, a.text) @@ search_query_main(s.language, $2))) found \
         WHERE place <= $4 ORDER BY id, place",
    )
    .bind(books)
    .bind(query)
    .bind(words::containing(query))
    .bind(EXCERPTS as i64)
    .fetch_all(&mut *tx)
    .await;
    let found: Vec<(Uuid, Jsonb<Value>)> = found.map_err(words::error)?;
    tx.commit().await?;
    let mut articles: HashMap<Uuid, Vec<Value>> = HashMap::new();
    for (book, article) in found {
        articles.entry(book).or_default().push(article.0);
    }
    Ok(articles)
}

/// An excerpt of a passage, with its own location.
fn show(hit: &Hit, found: &HashSet<String>) -> Value {
    let range = excerpt::choose(&hit.content, found);
    let text = &hit.content[range.clone()];
    let mut location: Value = serde_json::from_str(&hit.location).unwrap_or_default();
    if let Some(offset) = location["offset"].as_u64() {
        location["offset"] = json!(offset + visible_chars(&hit.content[..range.start]) as u64);
    }
    json!({
        "format": hit.format,
        "position": hit.position,
        "location": location,
        "length": visible_chars(text),
        "text": excerpt::pieces(text, found),
        "cut_start": range.start > 0,
        "cut_end": range.end < hit.content.len(),
    })
}

#[derive(Deserialize)]
struct LimitQuery {
    limit: Option<i64>,
}

/// Similar books: those with the nearest vectors.
async fn similar(
    State(state): State<AppState>,
    user: AuthUser,
    Path(book_id): Path<Uuid>,
    Query(lq): Query<LimitQuery>,
) -> Result<Json<Value>, AppError> {
    let library_id = book_library(&state.pool, book_id).await?;
    auth::library_access(&state.pool, &user, library_id).await?;
    let limit = lq.limit.unwrap_or(10).clamp(1, 50);

    let rows = sqlx::query_as::<_, Similar>(sqlx::AssertSqlSafe(format!(
        "SELECT b.id, b.kind, b.title, \
         ARRAY(SELECT a.name FROM book_authors ba JOIN authors a ON a.id = ba.author_id \
               WHERE ba.book_id = b.id AND ba.main \
         AND b.kind NOT IN ('newspaper', 'magazine') ORDER BY ba.position LIMIT 50), \
         b.has_cover, CASE WHEN {PERIODICAL} THEN {ISSUE} END, (e.embedding <=> ref.embedding)::float8 AS dist \
         FROM book_embeddings ref \
         JOIN book_embeddings e ON e.book_id <> ref.book_id \
         JOIN books b ON b.id = e.book_id \
         WHERE ref.book_id = $1 AND ref.embedding IS NOT NULL AND e.embedding IS NOT NULL \
         AND b.library_id = $2 AND b.deleted_at IS NULL \
         ORDER BY e.embedding <=> ref.embedding LIMIT $3"
    )))
    .bind(book_id)
    .bind(library_id)
    .bind(limit)
    .fetch_all(&state.pool)
    .await?;

    Ok(Json(json!({ "results": to_results(rows) })))
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use sqlx::PgPool;

    use super::*;
    use crate::test_support::{embeddings_server, epub, index, TestApp, Token};

    async fn find(app: &TestApp, who: &Token, library: Uuid, query: &str) -> Value {
        let query: String = query.bytes().map(|b| format!("%{b:02x}")).collect();
        app.get_json(who, &format!("/libraries/{library}/search?q={query}"))
            .await
    }

    fn ids(answer: &Value) -> Vec<&Value> {
        let results = answer["results"].as_array().unwrap();
        results.iter().map(|r| &r["id"]).collect()
    }

    /// Words highlighted in the first excerpt of the first book.
    fn found(answer: &Value) -> Vec<&str> {
        let pieces = answer["results"][0]["passages"][0]["text"].as_array();
        let pieces = pieces.unwrap().iter().filter(|p| p["found"] == true);
        pieces.map(|p| p["text"].as_str().unwrap()).collect()
    }

    #[sqlx::test]
    async fn words_and_meaning_are_searched_together(pool: PgPool) {
        let app = TestApp::new(pool);
        let _server = embeddings_server(&app).await;
        let (library, other) = (app.library().await, app.library().await);
        let reader = app.member(library, "read", false).await;
        let text = "The weary horses were running along the river when the summer ended, \
            and nobody could remember the name of that forgotten little town.";
        // The stand-in finds "river water mill" close, but not all of its words
        // are there.
        let near = app
            .book(library, "EPUB", &epub(&["river water flows"]))
            .await;
        let exact = app
            .book(
                library,
                "EPUB",
                &epub(&["Intro", "the river, a water mill"]),
            )
            .await;
        let horses = app.book(library, "EPUB", &epub(&[text])).await;
        app.book(other, "EPUB", &epub(&["river water mill"])).await;
        index(&app).await.unwrap();

        let answer = find(&app, &reader, library, "river water mill").await;
        assert_eq!(answer["meaning"], "on");
        assert_eq!(ids(&answer)[..2], [&json!(exact), &json!(near)]);
        let passage = &answer["results"][0]["passages"][0];
        let location = json!({ "spine": 1, "href": "c1.xhtml", "offset": 0 });
        assert_eq!(passage["location"], location);
        assert_eq!(passage["length"], 19);
        assert_eq!(found(&answer), ["river", "water", "mill"]);

        // Quotes: these words only.
        let answer = find(&app, &reader, library, "\"water mill\"").await;
        assert_eq!(answer["meaning"], "off");
        assert_eq!(ids(&answer), [&json!(exact)]);

        // Other forms of the words are highlighted.
        let answer = find(&app, &reader, library, "horse runs").await;
        assert_eq!(ids(&answer)[0], &json!(horses));
        assert_eq!(found(&answer), ["horses", "running"]);

        let path = format!("/libraries/{other}/search?q=river");
        assert_eq!(app.get(&reader, &path).await.0, StatusCode::FORBIDDEN);
        assert!(ids(&find(&app, &reader, library, "xylophone").await).is_empty());
        assert!(ids(&find(&app, &reader, library, " ").await).is_empty());
    }

    #[sqlx::test]
    async fn names_come_first_and_books_appear_once(pool: PgPool) {
        let app = TestApp::new(pool);
        let _server = embeddings_server(&app).await;
        let library = app.library().await;
        let admin = app.member(library, "admin", false).await;
        let chapters = ["Dumas wrote", "Dumas ate", "Dumas slept", "Dumas left"];
        let about = app.book(library, "EPUB", &epub(&chapters)).await;
        let by = app.book(library, "MOBI", b"no text").await;
        let edit = json!({ "title": "Le Comte", "authors": ["Alexandre Dumas"] });
        app.patch(&admin, &format!("/books/{by}"), edit).await;
        index(&app).await.unwrap();
        let answer = find(&app, &admin, library, "dumas").await;
        assert_eq!(ids(&answer), [&json!(by), &json!(about)]);
        assert_eq!(answer["results"][0]["passages"], json!([]));
        let passages = answer["results"][1]["passages"].as_array().unwrap();
        assert_eq!(passages.len(), EXCERPTS);
    }

    #[sqlx::test]
    async fn words_are_found_without_the_embeddings_server(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let reader = app.member(library, "read", false).await;
        let long = format!(
            "{} L’été, près du fleuve.",
            "Il ne se passait rien. ".repeat(30)
        );
        let book = app.book(library, "EPUB", &epub(&[&long])).await;
        index(&app).await.unwrap();
        let answer = find(&app, &reader, library, "ete fleuves").await;
        assert_eq!(answer["meaning"], "off");
        assert_eq!(ids(&answer), [&json!(book)]);
        assert_eq!(found(&answer), ["été", "fleuve"]);

        // The excerpt is located inside its passage.
        let passage = &answer["results"][0]["passages"][0];
        assert_eq!(passage["cut_start"], true);
        assert_eq!(passage["cut_end"], false);
        let shown: String = passage["text"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p["text"].as_str().unwrap())
            .collect();
        let offset = passage["location"]["offset"].as_u64().unwrap() as usize;
        let visible = |text: &str| -> String { text.split_whitespace().collect() };
        let rest: String = visible(&long).chars().skip(offset).collect();
        assert_eq!(rest, visible(&shown));

        let server = embeddings_server(&app).await;
        server.abort();
        let _ = server.await;
        let answer = find(&app, &reader, library, "fleuve").await;
        assert_eq!(answer["meaning"], "failed");
        assert_eq!(ids(&answer), [&json!(book)]);
    }

    #[test]
    fn excluded_words_have_no_meaning_to_search_for() {
        assert_eq!(without_exclusions("rose -film nom"), "rose nom");
        assert_eq!(without_exclusions("-film"), "");
    }

    #[sqlx::test]
    async fn words_can_be_typed_with_separate_accents(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let reader = app.member(library, "read", false).await;
        let file = epub(&["Il passait tout son été au bord de la mer."]);
        let book = app.book(library, "EPUB", &file).await;
        index(&app).await.unwrap();
        let answer = find(&app, &reader, library, "e\u{301}te\u{301}").await;
        assert_eq!(ids(&answer), [&json!(book)]);
        assert_eq!(found(&answer), ["été"]);
    }
}
