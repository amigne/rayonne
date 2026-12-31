//! Suggests books from what a user thought of others, and tells why.
//!
//! Tastes are not averaged into one: a book is compared with each book that the
//! user liked or disliked, and suggestions are taken in turn from their different
//! interests. Every suggestion comes from a book that they rated, which is the
//! reason given. Without vectors, authors, series and subjects still work.

use std::collections::{HashMap, HashSet};

use serde::Serialize;
use serde_json::Value;
use sqlx::types::Json;
use sqlx::PgPool;
use uuid::Uuid;

use crate::absent::{Absent, Outside};
use crate::embed;
use crate::issues::{ISSUE, PERIODICAL};
use crate::kind::Kind;
use crate::names::Field;
use crate::sources::{self, Question, Topic};

/// Ratings that count, the strongest ones first.
const MAX_OPINIONS: usize = 200;
/// Different interests looked for.
const MAX_INTERESTS: usize = 10;
/// Books looked at around each interest.
const NEAR: i64 = 40;
/// Books looked at for all authors, series, or subjects.
const SAME: i64 = 200;
/// Books that tell how close two books usually are.
const SAMPLE: i64 = 100;
/// Mean and standard deviation of the similarity of two books, when there are too
/// few to measure it. From 49 varied books with voyage-4-nano.
const USUAL: (f64, f64) = (0.455, 0.105);
const FEW: usize = 20;
/// Authors, and subjects, that sources are asked about.
const MAX_TOPICS: usize = 4;
/// Weakest link that can be given as a reason.
const MIN_REASON: f64 = 0.12;

/// Books `b` of the libraries `$1` that the user `$2` neither knows nor refused.
/// Refusing a volume refuses the rest of its series.
const FRESH: &str = "b.library_id = ANY($1) AND b.deleted_at IS NULL \
     AND NOT EXISTS (SELECT 1 FROM reading_status s WHERE s.book_id = b.id AND s.user_id = $2) \
     AND NOT EXISTS (SELECT 1 FROM appreciations a \
       WHERE a.book_id = b.id AND a.user_id = $2 AND a.criterion <> 'ebook') \
     AND NOT EXISTS (SELECT 1 FROM dismissals d JOIN books x ON x.id = d.book_id \
       WHERE d.user_id = $2 AND (x.id = b.id OR x.series_id = b.series_id))";

const AUTHORS: &str =
    "ARRAY(SELECT v.name FROM book_authors l JOIN authors v ON v.id = l.author_id \
     WHERE l.book_id = b.id AND l.main AND b.kind NOT IN ('newspaper', 'magazine') \
     ORDER BY l.position LIMIT 50)";
const TAGS: &str = "ARRAY(SELECT v.name FROM book_tags l JOIN tags v ON v.id = l.tag_id \
     WHERE l.book_id = b.id ORDER BY v.name LIMIT 50)";
const SERIES: &str = "(SELECT v.name FROM series v WHERE v.id = b.series_id)";
const VECTOR: &str =
    "(SELECT e.embedding::vector::real[] FROM book_embeddings e WHERE e.book_id = b.id)";

/// A book that the user rated.
#[derive(sqlx::FromRow)]
struct Rated {
    kind: Kind,
    id: Uuid,
    title: String,
    /// Average of the criteria about the book, the overall rating counting twice.
    rating: f64,
    authors: Vec<String>,
    series: Option<String>,
    tags: Vec<String>,
    language: Option<String>,
    vector: Option<Vec<f32>>,
}

impl Rated {
    /// From -1 to 1. The square root brings a 4 closer to a 5 than to a 3.
    fn opinion(&self) -> f64 {
        let opinion = (self.rating - 3.0) / 2.0;
        opinion.abs().sqrt().copysign(opinion)
    }
}

/// What a book is judged by.
#[derive(Default, Serialize, sqlx::FromRow)]
pub struct About {
    pub title: String,
    pub authors: Vec<String>,
    pub series: Option<String>,
    #[serde(skip)]
    pub series_index: f64,
    #[serde(skip)]
    pub tags: Vec<String>,
    #[serde(skip)]
    pub vector: Option<Vec<f32>>,
}

#[derive(Serialize, sqlx::FromRow)]
pub struct Candidate {
    pub id: Uuid,
    library_id: Uuid,
    #[serde(rename = "type")]
    kind: Kind,
    has_cover: bool,
    /// Only for newspapers and magazines.
    issue: Option<Json<Value>>,
    #[serde(flatten)]
    #[sqlx(flatten)]
    about: About,
}

impl AsRef<About> for Candidate {
    fn as_ref(&self) -> &About {
        &self.about
    }
}

/// What links a suggestion to a book that the user rated.
#[derive(Clone, PartialEq, Debug, Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Link {
    Series { name: String },
    Author { name: String },
    Tags { names: Vec<String> },
    Similar,
}

#[derive(Serialize)]
pub struct Because {
    pub id: Uuid,
    title: String,
    rating: f64,
}

#[derive(Serialize)]
pub struct Suggestion<B> {
    #[serde(flatten)]
    pub book: B,
    pub reason: Link,
    pub because: Because,
}

#[derive(Serialize)]
pub struct Suggestions {
    pub results: Vec<Suggestion<Candidate>>,
    /// Books that no library of the user has.
    pub absent: Vec<Suggestion<Absent>>,
    /// Whether asking sources would bring more of them.
    pub incomplete: bool,
    /// Books that the user rated, and those that they liked.
    pub rated: usize,
    pub liked: usize,
}

/// What a user thinks of the books that they rated.
struct Profile {
    rated: Vec<Rated>,
    /// Positions of the books that they liked.
    liked: Vec<usize>,
    interests: Interests,
    /// How much each subject says about a book.
    subjects: HashMap<String, f64>,
}

impl Profile {
    /// `hidden` are libraries that are not to be told about.
    async fn load(
        pool: &PgPool,
        user: Uuid,
        (libraries, hidden): (&[Uuid], &[Uuid]),
    ) -> sqlx::Result<Self> {
        // Those of libraries that the user has lost count no more: the reasons
        // would name books that they cannot open.
        let mut rated: Vec<Rated> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "SELECT b.id, b.kind, b.title, a.rating, {AUTHORS} AS authors, {SERIES} AS series, \
             {TAGS} AS tags, {VECTOR} AS vector, \
             (SELECT v.code FROM book_languages l JOIN languages v ON v.id = l.language_id \
              WHERE l.book_id = b.id ORDER BY l.position LIMIT 1) AS language \
             FROM (SELECT book_id, max(updated_at) AS at, \
                     (sum(rating * CASE criterion WHEN 'overall' THEN 2 ELSE 1 END)::float8 \
                      / sum(CASE criterion WHEN 'overall' THEN 2 ELSE 1 END)) AS rating \
                   FROM appreciations WHERE user_id = $1 AND criterion <> 'ebook' \
                   GROUP BY book_id) a \
             JOIN books b ON b.id = a.book_id \
             JOIN library_members m ON m.library_id = b.library_id AND m.user_id = $1 \
             WHERE b.deleted_at IS NULL AND b.library_id <> ALL($3) ORDER BY abs(a.rating - 3) DESC, a.at DESC, b.id LIMIT $2"
        )))
        .bind(user)
        .bind(MAX_OPINIONS as i64)
        .bind(hidden)
        .fetch_all(pool)
        .await?;
        for book in &mut rated {
            normalize(&mut book.vector);
        }
        let liked: Vec<usize> = (0..rated.len())
            .filter(|&i| rated[i].opinion() > 0.0)
            .collect();
        Ok(Self {
            interests: Interests::new(&rated, &liked),
            subjects: match liked.is_empty() {
                true => HashMap::new(),
                false => subjects(pool, libraries, &rated).await?,
            },
            rated,
            liked,
        })
    }

    /// What to ask to find books that the libraries lack: the authors and the
    /// subjects of the books that the user liked, taken in turn from their
    /// interests.
    fn questions(&self) -> Vec<Question> {
        let taste = Taste::new(&self.rated, &self.subjects, USUAL);
        let mut books: Vec<(usize, usize)> = Vec::new();
        let mut taken: HashMap<usize, usize> = HashMap::new();
        for &i in &self.liked {
            let turn = taken.entry(self.interests.of[&i]).or_default();
            books.push((*turn, i));
            *turn += 1;
        }
        books.sort();
        let books: Vec<&Rated> = books.into_iter().map(|(_, i)| &self.rated[i]).collect();

        let mut authors = Vec::new();
        let mut subjects = Vec::new();
        let mut seen = HashSet::new();
        for book in books {
            let author = book.authors.first().filter(|name| {
                sources::is_someone(name) && taste.author(name).is_some_and(|liking| liking > 0.0)
            });
            let subject = book
                .tags
                .iter()
                .map(|name| (taste.tag(name).unwrap_or(0.0), name))
                .filter(|(value, _)| 0.7 * value >= MIN_REASON)
                .max_by(|a, b| a.0.total_cmp(&b.0));
            let mut ask = |list: &mut Vec<Question>, field: Field, name: &String| {
                if list.len() < MAX_TOPICS && seen.insert((field.key(name), field == Field::Tags)) {
                    list.push(Question {
                        topic: match field {
                            Field::Authors => Topic::Author(first_last(name)),
                            _ => Topic::Subject(name.to_lowercase()),
                        },
                        language: book.language.clone(),
                    });
                }
            };
            if let Some(name) = author {
                ask(&mut authors, Field::Authors, name);
            }
            if let Some((_, name)) = subject {
                ask(&mut subjects, Field::Tags, name);
            }
        }
        authors.into_iter().chain(subjects).collect()
    }
}

/// "Last, First" as "First Last".
fn first_last(name: &str) -> String {
    match name.split_once(", ") {
        Some((last, first)) if !first.contains(',') => format!("{first} {last}"),
        _ => name.to_string(),
    }
}

/// What sources can be asked about for a user.
pub async fn questions(
    pool: &PgPool,
    user: Uuid,
    reach: (&[Uuid], &[Uuid]),
) -> sqlx::Result<Vec<Question>> {
    Ok(Profile::load(pool, user, reach).await?.questions())
}

/// Recommends books of `libraries` to a user, and some that they lack if there is
/// something `outside` to find them. Sources are not asked here: only the answers
/// that they gave before count.
pub async fn suggest(
    pool: &PgPool,
    user: Uuid,
    (libraries, hidden): (&[Uuid], &[Uuid]),
    limit: usize,
    outside: Option<&Outside>,
) -> sqlx::Result<Suggestions> {
    let profile = Profile::load(pool, user, (libraries, hidden)).await?;
    let mut found = Suggestions {
        results: Vec::new(),
        absent: Vec::new(),
        incomplete: false,
        rated: profile.rated.len(),
        liked: profile.liked.len(),
    };
    if profile.liked.is_empty() || libraries.is_empty() {
        return Ok(found);
    }

    let known = known(pool, user).await?;
    let mut candidates = candidates(pool, user, libraries, &profile).await?;
    // Up to 50,000 titles to compare.
    candidates = blocking(move || {
        let known = Known::new(known);
        candidates.retain(|c| !known.has(&c.about.title, &c.about.authors, c.about.volume()));
        candidates
    })
    .await?;
    // Common subjects are not enough to send readers of books to the news.
    let kinds: HashSet<Kind> = profile
        .liked
        .iter()
        .map(|&i| profile.rated[i].kind)
        .collect();
    candidates.retain(|c| !c.kind.is_periodical() || kinds.contains(&c.kind));
    let usual = usual_similarity(pool, libraries).await?;
    let mut works = Vec::new();
    let mut share = 0;
    if let Some(outside) = outside {
        let questions = profile.questions();
        (works, found.incomplete) = outside.works(pool, user, &questions).await?;
        share = outside.share;
    }

    // Some hundred thousand comparisons.
    (found.results, found.absent) = blocking(move || {
        let taste = Taste::new(&profile.rated, &profile.subjects, usual);
        let mut results = choose(taste.judge_all(candidates), &profile, limit);
        let mut works = taste.judge_all(works);
        for (work, opinion) in &mut works {
            opinion.score *= work.quality;
        }
        let absent = choose(works, &profile, most_absent(share, results.len(), limit));
        results.truncate(limit - absent.len());
        (results, absent)
    })
    .await?;
    Ok(found)
}

/// Long computations, away from the threads that serve requests.
async fn blocking<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> sqlx::Result<T> {
    let done = tokio::task::spawn_blocking(work).await;
    done.map_err(|e| sqlx::Error::Io(std::io::Error::other(e)))
}

/// How many absent books can go with `present` others, of which some leave their
/// place, without exceeding a share of what is shown.
fn most_absent(share: usize, present: usize, limit: usize) -> usize {
    let fits = |absent: usize| {
        let shown = absent + present.min(limit - absent);
        absent * 100 <= share * shown
    };
    (0..=limit)
        .rev()
        .find(|absent| fits(*absent))
        .unwrap_or_default()
}

impl About {
    fn volume(&self) -> Option<f64> {
        self.series.as_ref().map(|_| self.series_index)
    }
}

/// Books that a user knows, among which recommendations are not looked for.
const MAX_KNOWN: i64 = 50_000;
/// Of their titles, which is enough to tell them apart.
const MAX_KNOWN_CHARS: usize = 300;

/// Books that a user read, rated or refused, in any library: another copy is not
/// news to them.
#[derive(Default)]
struct Known(HashMap<String, Vec<Option<f64>>>);

/// The title, the first author and the volume of a book.
type KnownBook = (String, Vec<String>, Option<f64>);

impl Known {
    fn new(books: Vec<KnownBook>) -> Self {
        let mut known = Self::default();
        for (title, authors, volume) in books {
            known.add(&title, &authors, volume);
        }
        known
    }

    fn key(title: &str, authors: &[String]) -> Option<String> {
        let author = Field::Authors.key(authors.first()?);
        let title: String = title.chars().take(MAX_KNOWN_CHARS).collect();
        Some(format!("{}\n{author}", Field::Tags.key(&title)))
    }

    /// Volumes of a series may all have the same title.
    fn has(&self, title: &str, authors: &[String], volume: Option<f64>) -> bool {
        Self::key(title, authors)
            .and_then(|key| self.0.get(&key))
            .is_some_and(|volumes| {
                let same = |v: &Option<f64>| v.is_none() || volume.is_none() || *v == volume;
                volumes.iter().any(same)
            })
    }

    fn add(&mut self, title: &str, authors: &[String], volume: Option<f64>) {
        if let Some(key) = Self::key(title, authors) {
            self.0.entry(key).or_default().push(volume);
        }
    }
}

async fn known(pool: &PgPool, user: Uuid) -> sqlx::Result<Vec<KnownBook>> {
    sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "SELECT left(b.title, {MAX_KNOWN_CHARS}), ({AUTHORS})[1:1], CASE WHEN b.series_id IS NOT NULL THEN b.series_index END \
         FROM books b WHERE b.id IN ( \
           SELECT book_id FROM reading_status WHERE user_id = $1 \
           UNION SELECT book_id FROM appreciations WHERE user_id = $1 AND criterion <> 'ebook' \
           UNION SELECT book_id FROM dismissals WHERE user_id = $1) LIMIT $2"
        )))
        .bind(user)
        .bind(MAX_KNOWN)
        .fetch_all(pool)
        .await
}

/// How much each subject says about a book: nearly nothing if most books have it.
async fn subjects(
    pool: &PgPool,
    libraries: &[Uuid],
    rated: &[Rated],
) -> sqlx::Result<HashMap<String, f64>> {
    let names = lowercase(rated.iter().flat_map(|r| &r.tags));
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM books WHERE library_id = ANY($1) AND deleted_at IS NULL",
    )
    .bind(libraries)
    .fetch_one(pool)
    .await?;
    let counts: Vec<(String, i64)> = sqlx::query_as(
        "SELECT lower(v.name), count(*) FROM tags v JOIN book_tags l ON l.tag_id = v.id \
         WHERE v.library_id = ANY($1) AND lower(v.name) = ANY($2) GROUP BY 1",
    )
    .bind(libraries)
    .bind(names)
    .fetch_all(pool)
    .await?;
    let total = total as f64 + 1.0;
    let mut weights = HashMap::new();
    for (name, count) in counts {
        let weight = (total / (count as f64).max(1.0)).ln().max(0.0) / total.ln();
        weights.insert(Field::Tags.key(&name), weight);
    }
    Ok(weights)
}

fn lowercase<'a>(names: impl Iterator<Item = &'a String>) -> Vec<String> {
    let names: HashSet<String> = names.map(|name| name.to_lowercase()).collect();
    names.into_iter().collect()
}

/// Adds "last, first" to "first last", and the other way round.
fn both_orders(names: Vec<String>) -> Vec<String> {
    let other = |name: &String| match name.split_once(", ") {
        Some((last, first)) => Some(format!("{first} {last}")),
        None => name
            .rsplit_once(' ')
            .map(|(first, last)| format!("{last}, {first}")),
    };
    let others: Vec<String> = names.iter().filter_map(other).collect();
    names.into_iter().chain(others).collect()
}

/// Groups of books that the user liked.
struct Interests {
    centres: Vec<Vec<f32>>,
    /// By position among the rated books. Those without a vector have their own.
    of: HashMap<usize, usize>,
}

impl Interests {
    /// Starts from books as different as possible, and joins the others to the
    /// closest one.
    fn new(rated: &[Rated], liked: &[usize]) -> Self {
        let vectors: Vec<(usize, &Vec<f32>)> = liked
            .iter()
            .filter_map(|&i| Some((i, rated[i].vector.as_ref()?)))
            .collect();
        // Similarity with the closest starting point, and which one it is.
        let mut closest = vec![(f64::MIN, 0); vectors.len()];
        let mut starts = 0;
        while starts < MAX_INTERESTS.min(vectors.len()) {
            let far = (0..vectors.len()).min_by(|&a, &b| closest[a].0.total_cmp(&closest[b].0));
            let start = vectors[far.expect("not empty")].1;
            for (place, (_, vector)) in closest.iter_mut().zip(&vectors) {
                let similarity = dot(start, vector);
                if similarity > place.0 {
                    *place = (similarity, starts);
                }
            }
            starts += 1;
        }
        let mut centres = vec![Vec::new(); starts];
        let mut of = HashMap::new();
        for ((i, vector), (_, interest)) in vectors.iter().zip(&closest) {
            of.insert(*i, *interest);
            let centre: &mut Vec<f32> = &mut centres[*interest];
            centre.resize(vector.len(), 0.0);
            for (sum, x) in centre.iter_mut().zip(*vector) {
                *sum += x * rated[*i].opinion() as f32;
            }
        }
        for (other, i) in liked.iter().enumerate() {
            of.entry(*i).or_insert(starts + other);
        }
        // Copies of a starting point leave some without books.
        centres.retain(|centre| !centre.is_empty());
        Self { centres, of }
    }
}

/// How long to look for the books that are close to one interest.
const NEAR_TIMEOUT: &str = "5s";

/// Books close to these interests, with their series. When this takes too long, those found
/// so far: authors, series and subjects give others.
async fn near(
    pool: &PgPool,
    user: Uuid,
    libraries: &[Uuid],
    centres: &[Vec<f32>],
    timeout: &str,
) -> sqlx::Result<Vec<(Uuid, Option<Uuid>)>> {
    let mut found = Vec::new();
    let mut tx = pool.begin().await?;
    // Go on through the index until enough books are found.
    sqlx::query(
        "SELECT set_config('hnsw.iterative_scan', 'relaxed_order', true), \
         set_config('statement_timeout', $1, true)",
    )
    .bind(timeout)
    .execute(&mut *tx)
    .await?;
    for centre in centres {
        let books: sqlx::Result<Vec<(Uuid, Option<Uuid>)>> =
            sqlx::query_as(sqlx::AssertSqlSafe(format!(
                "SELECT b.id, b.series_id FROM book_embeddings e JOIN books b ON b.id = e.book_id \
                 WHERE e.embedding IS NOT NULL AND {FRESH} \
                 ORDER BY e.embedding <=> $3::halfvec LIMIT $4"
            )))
            .bind(libraries)
            .bind(user)
            .bind(embed::to_pg(centre))
            .bind(NEAR)
            .fetch_all(&mut *tx)
            .await;
        match books {
            Ok(books) => found.extend(books),
            Err(sqlx::Error::Database(e)) if e.code().as_deref() == Some("57014") => {
                tracing::warn!("recommendations: looking for similar books takes too long");
                break;
            }
            Err(e) => return Err(e),
        }
    }
    Ok(found)
}

/// Books worth comparing: close to an interest, or with an author, a series or a
/// subject in common with a book that the user liked. One by series, the next to
/// read.
async fn candidates(
    pool: &PgPool,
    user: Uuid,
    libraries: &[Uuid],
    profile: &Profile,
) -> sqlx::Result<Vec<Candidate>> {
    let centres = &profile.interests.centres;
    let mut found = near(pool, user, libraries, centres, NEAR_TIMEOUT).await?;

    let liked = || profile.liked.iter().map(|&i| &profile.rated[i]);
    for (names, join) in [
        (
            both_orders(lowercase(liked().flat_map(|r| &r.authors))),
            "authors v JOIN book_authors l ON l.author_id = v.id AND l.main \
             JOIN books b ON b.id = l.book_id",
        ),
        (
            lowercase(liked().filter_map(|r| r.series.as_ref())),
            "series v JOIN books b ON b.series_id = v.id",
        ),
        (
            lowercase(liked().flat_map(|r| &r.tags)),
            "tags v JOIN book_tags l ON l.tag_id = v.id JOIN books b ON b.id = l.book_id",
        ),
    ] {
        found.extend(
            sqlx::query_as::<_, (Uuid, Option<Uuid>)>(sqlx::AssertSqlSafe(format!(
                "SELECT b.id, b.series_id FROM {join} \
                 WHERE v.library_id = ANY($1) AND lower(v.name) = ANY($3) AND {FRESH} \
                 GROUP BY b.id ORDER BY count(*) DESC, b.added_at DESC, b.id LIMIT $4"
            )))
            .bind(libraries)
            .bind(user)
            .bind(names)
            .bind(SAME)
            .fetch_all(pool)
            .await?,
        );
    }

    // The volume after the last one that the user knows, else the first one. Of a
    // newspaper or a magazine, the last issue.
    const NUMBER: &str =
        "CASE WHEN b.kind IN ('newspaper', 'magazine') THEN 0 ELSE b.series_index END";
    let series: HashSet<Uuid> = found.iter().filter_map(|(_, series)| *series).collect();
    let volumes: Vec<Uuid> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT DISTINCT ON (b.series_id) b.id FROM books b \
         WHERE {FRESH} AND b.series_id = ANY($3) \
         ORDER BY b.series_id, {NUMBER} <= COALESCE(( \
             SELECT max(k.series_index) FROM books k WHERE k.series_id = b.series_id AND ( \
               EXISTS (SELECT 1 FROM reading_status s WHERE s.book_id = k.id AND s.user_id = $2) \
               OR EXISTS (SELECT 1 FROM appreciations a \
                 WHERE a.book_id = k.id AND a.user_id = $2 AND a.criterion <> 'ebook')) \
           ), '-infinity'), {NUMBER}, b.pubdate DESC NULLS LAST, b.id"
    )))
    .bind(libraries)
    .bind(user)
    .bind(series.into_iter().collect::<Vec<_>>())
    .fetch_all(pool)
    .await?;
    let alone = found.iter().filter(|(_, series)| series.is_none());
    let books: Vec<Uuid> = alone.map(|(book, _)| *book).chain(volumes).collect();

    let mut books: Vec<Candidate> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT b.id, b.library_id, b.kind, b.title, b.has_cover, b.series_index, \
         CASE WHEN {PERIODICAL} THEN {ISSUE} END AS issue, \
         {AUTHORS} AS authors, {SERIES} AS series, {TAGS} AS tags, {VECTOR} AS vector \
         FROM books b WHERE b.id = ANY($1) ORDER BY b.added_at DESC, b.id"
    )))
    .bind(books)
    .fetch_all(pool)
    .await?;
    for book in &mut books {
        normalize(&mut book.about.vector);
    }
    Ok(books)
}

/// Mean and standard deviation of the similarity of two books. They depend on the
/// model and on how varied the libraries are.
async fn usual_similarity(pool: &PgPool, libraries: &[Uuid]) -> sqlx::Result<(f64, f64)> {
    let mut sample: Vec<Option<Vec<f32>>> = sqlx::query_scalar(
        "SELECT e.embedding::vector::real[] FROM book_embeddings e WHERE e.book_id IN ( \
           SELECT id FROM books WHERE library_id = ANY($1) AND deleted_at IS NULL \
           ORDER BY md5(id::text) LIMIT $2)",
    )
    .bind(libraries)
    .bind(SAMPLE)
    .fetch_all(pool)
    .await?;
    sample.iter_mut().for_each(normalize);
    let sample: Vec<Vec<f32>> = sample.into_iter().flatten().collect();
    if sample.len() < FEW {
        return Ok(USUAL);
    }
    let pairs = (0..sample.len()).flat_map(|i| (0..i).map(move |j| (i, j)));
    let all: Vec<f64> = pairs.map(|(i, j)| dot(&sample[i], &sample[j])).collect();
    let mean = all.iter().sum::<f64>() / all.len() as f64;
    let variance = all.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / all.len() as f64;
    Ok((mean, variance.sqrt().max(0.01)))
}

fn normalize(vector: &mut Option<Vec<f32>>) {
    if let Some(vector) = vector {
        let length = dot(vector, vector).sqrt() as f32;
        if length > 0.0 {
            vector.iter_mut().for_each(|x| *x /= length);
        }
    }
}

fn dot(a: &[f32], b: &[f32]) -> f64 {
    // By lanes, which the compiler turns into vector instructions.
    let (a, a_rest) = a.as_chunks::<8>();
    let (b, b_rest) = b.as_chunks::<8>();
    let mut lanes = [0f32; 8];
    for (x, y) in a.iter().zip(b) {
        for i in 0..8 {
            lanes[i] += x[i] * y[i];
        }
    }
    let rest: f32 = a_rest.iter().zip(b_rest).map(|(x, y)| x * y).sum();
    f64::from(lanes.iter().sum::<f32>() + rest)
}

/// What the user thought of the books with the same name on them.
#[derive(Default)]
struct Liking {
    sum: f64,
    count: f64,
    /// The one that they liked most.
    best: Option<usize>,
}

impl Liking {
    /// From -1 to 1. One book says less than several.
    fn value(&self) -> f64 {
        self.sum / (self.count + 0.5)
    }
}

/// What the user thinks of a candidate.
struct Opinion {
    score: f64,
    link: Link,
    /// Position of the book that explains it among the rated ones.
    because: usize,
}

struct Taste<'a> {
    rated: &'a [Rated],
    opinions: Vec<f64>,
    authors: HashMap<String, Liking>,
    series: HashMap<String, Liking>,
    tags: HashMap<String, Liking>,
    /// Of each book, by their key.
    own_tags: Vec<HashMap<String, &'a String>>,
    subjects: &'a HashMap<String, f64>,
    usual: (f64, f64),
}

impl<'a> Taste<'a> {
    fn new(rated: &'a [Rated], subjects: &'a HashMap<String, f64>, usual: (f64, f64)) -> Self {
        let opinions: Vec<f64> = rated.iter().map(Rated::opinion).collect();
        let likings = |field: Field, names: fn(&Rated) -> Vec<&String>| {
            let mut likings: HashMap<String, Liking> = HashMap::new();
            for (i, book) in rated.iter().enumerate() {
                let keys: HashSet<String> =
                    names(book).iter().map(|name| field.key(name)).collect();
                for key in keys.into_iter().filter(|key| !key.is_empty()) {
                    let liking = likings.entry(key).or_default();
                    liking.sum += opinions[i];
                    liking.count += 1.0;
                    if liking.best.is_none_or(|best| opinions[i] > opinions[best]) {
                        liking.best = Some(i);
                    }
                }
            }
            likings
        };
        Self {
            authors: likings(Field::Authors, |r| r.authors.iter().collect()),
            series: likings(Field::Series, |r| r.series.iter().collect()),
            tags: likings(Field::Tags, |r| r.tags.iter().collect()),
            own_tags: rated
                .iter()
                .map(|book| {
                    // The first one, if several have the same key.
                    let tags = book.tags.iter().rev();
                    tags.map(|tag| (Field::Tags.key(tag), tag)).collect()
                })
                .collect(),
            rated,
            opinions,
            subjects,
            usual,
        }
    }

    /// From 0, for two books with little more in common than usual, to 1. With the
    /// model measured, half of the books of the same genre are 1.7 deviations above
    /// the mean, and 95 % of the others are below 1.2.
    fn closeness(&self, a: &[f32], b: &[f32]) -> f64 {
        let (mean, deviation) = self.usual;
        (((dot(a, b) - mean) / deviation - 1.0) / 2.5).clamp(0.0, 1.0)
    }

    fn author(&self, name: &str) -> Option<f64> {
        Some(self.authors.get(&Field::Authors.key(name))?.value())
    }

    /// Common subjects count less.
    fn tag(&self, name: &str) -> Option<f64> {
        let key = Field::Tags.key(name);
        let weight = self.subjects.get(&key).copied().unwrap_or(0.0);
        Some(self.tags.get(&key)?.value() * weight)
    }

    fn judge_all<B: AsRef<About>>(&self, books: Vec<B>) -> Vec<(B, Opinion)> {
        let judge = |book: B| self.judge(book.as_ref()).map(|opinion| (book, opinion));
        books.into_iter().filter_map(judge).collect()
    }

    /// Nothing if no book that the user liked speaks for this one.
    fn judge(&self, book: &About) -> Option<Opinion> {
        let mut against = 0.0;
        let mut links: Vec<(f64, Link, usize)> = Vec::new();

        if let Some(name) = &book.series {
            if let Some(liking) = self.series.get(&Field::Series.key(name)) {
                let name = name.clone();
                match (liking.value() > 0.0, liking.best) {
                    (true, Some(best)) => {
                        links.push((1.3 * liking.value(), Link::Series { name }, best))
                    }
                    _ => against -= liking.value(),
                }
            }
        }

        let authors = book.authors.iter().filter_map(|name| {
            let liking = self.authors.get(&Field::Authors.key(name))?;
            Some((self.author(name)?, name, liking.best?))
        });
        if let Some((value, name, best)) = authors.max_by(|a, b| a.0.total_cmp(&b.0)) {
            if value > 0.0 {
                links.push((0.8 * value, Link::Author { name: name.clone() }, best));
            } else {
                against -= 0.8 * value;
            }
        }

        // As the user's books spell them, since a source may do it in another way.
        let keys: HashSet<String> = book.tags.iter().map(|t| Field::Tags.key(t)).collect();
        let mut tags: Vec<(f64, &String, usize, &String)> = keys
            .iter()
            .filter_map(|key| {
                let best = self.tags.get(key)?.best?;
                let name = *self.own_tags[best].get(key)?;
                Some((self.tag(name)?, name, best, key))
            })
            .collect();
        tags.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(b.1)));
        let value = 0.7 * tags.iter().map(|t| t.0).sum::<f64>().clamp(-1.0, 1.0);
        if value > 0.0 {
            // Only those of the book given as the reason.
            let because = tags[0].2;
            let own = |t: &&(f64, &String, usize, &String)| {
                t.0 > 0.0 && self.own_tags[because].contains_key(t.3)
            };
            let names = tags.iter().filter(own).take(3);
            let names = names.map(|t| t.1.clone()).collect();
            links.push((value, Link::Tags { names }, because));
        } else {
            against -= value;
        }

        if let Some(vector) = &book.vector {
            let close = self.rated.iter().enumerate().filter_map(|(i, rated)| {
                let closeness = self.closeness(vector, rated.vector.as_ref()?);
                Some((closeness * self.opinions[i], i))
            });
            let (mut best, mut worst) = ((0.0, 0), 0.0);
            for (value, i) in close {
                if value > best.0 {
                    best = (value, i);
                }
                worst = value.min(worst);
            }
            if best.0 > 0.0 {
                links.push((best.0, Link::Similar, best.1));
            }
            against -= 0.7 * worst;
        }

        let score = links.iter().map(|link| link.0).sum::<f64>() - against;
        links.retain(|link| link.0 >= MIN_REASON);
        // A name says more than a resemblance, even a strong one.
        let clear = |link: &Link| match link {
            Link::Series { .. } => 2,
            Link::Author { .. } => 1,
            Link::Tags { .. } | Link::Similar => 0,
        };
        let (_, link, because) = links
            .into_iter()
            .max_by(|a, b| clear(&a.1).cmp(&clear(&b.1)).then(a.0.total_cmp(&b.0)))?;
        (score >= MIN_REASON).then_some(Opinion {
            score,
            link,
            because,
        })
    }
}

/// The best books, taking less and less from the same interest or author.
fn choose<B: AsRef<About>>(
    judged: Vec<(B, Opinion)>,
    profile: &Profile,
    limit: usize,
) -> Vec<Suggestion<B>> {
    struct Choice<B> {
        book: B,
        score: f64,
        link: Link,
        because: usize,
        interest: Option<usize>,
        author: Option<String>,
    }
    let mut choices: Vec<Choice<B>> = judged
        .into_iter()
        .map(|(book, opinion)| Choice {
            interest: profile.interests.of.get(&opinion.because).copied(),
            author: book
                .as_ref()
                .authors
                .first()
                .map(|name| Field::Authors.key(name)),
            book,
            score: opinion.score,
            link: opinion.link,
            because: opinion.because,
        })
        .collect();
    let mut chosen = Vec::new();
    let mut seen = Known::default();
    while chosen.len() < limit {
        let best = choices
            .iter()
            .enumerate()
            .max_by(|(_, a), (_, b)| a.score.total_cmp(&b.score));
        let Some((best, _)) = best else { break };
        let best = choices.swap_remove(best);
        // The same book may be in several libraries.
        let about = best.book.as_ref();
        if seen.has(&about.title, &about.authors, about.volume()) {
            continue;
        }
        seen.add(&about.title, &about.authors, about.volume());
        for other in &mut choices {
            if other.interest == best.interest {
                other.score *= 0.6;
            }
            if other.author.is_some() && other.author == best.author {
                other.score *= 0.6;
            }
        }
        let because = &profile.rated[best.because];
        chosen.push(Suggestion {
            book: best.book,
            reason: best.link,
            because: Because {
                id: because.id,
                title: because.title.clone(),
                rating: (because.rating * 10.0).round() / 10.0,
            },
        });
    }
    chosen
}

#[cfg(test)]
mod tests {
    use super::*;

    #[sqlx::test]
    async fn a_slow_search_gives_what_it_found(pool: PgPool) {
        let centre = vec![vec![1.0; 1024]];
        let user = Uuid::new_v4();
        let mut other = pool.begin().await.unwrap();
        sqlx::query("LOCK TABLE book_embeddings IN ACCESS EXCLUSIVE MODE")
            .execute(&mut *other)
            .await
            .unwrap();
        let found = near(&pool, user, &[], &centre, "100ms").await.unwrap();
        assert!(found.is_empty());
    }

    #[test]
    fn absent_books_never_exceed_their_share() {
        for share in 0..=100 {
            for present in 0..=30 {
                for limit in 1..=20 {
                    let most = most_absent(share, present, limit);
                    for absent in 0..=most {
                        let shown = absent + present.min(limit - absent);
                        assert!(absent * 100 <= share * shown);
                    }
                }
            }
        }
        assert_eq!(most_absent(25, 100, 12), 3);
        assert_eq!(most_absent(25, 3, 12), 1);
        assert_eq!(most_absent(25, 0, 12), 0);
        assert_eq!(most_absent(100, 0, 12), 12);
    }
}
