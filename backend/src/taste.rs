//! Suggests books from what a user thought of others, and tells why.
//!
//! Tastes are not averaged into one: a book is compared with each book that the
//! user liked or disliked, and suggestions are taken in turn from their different
//! interests. Every suggestion comes from a book that they rated, which is the
//! reason given. Without vectors, authors, series and subjects still work.

use std::collections::{HashMap, HashSet};

use serde::Serialize;
use sqlx::PgPool;
use uuid::Uuid;

use crate::embed;
use crate::names::Field;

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
     WHERE l.book_id = b.id ORDER BY l.position)";
const TAGS: &str = "ARRAY(SELECT v.name FROM book_tags l JOIN tags v ON v.id = l.tag_id \
     WHERE l.book_id = b.id ORDER BY v.name)";
const SERIES: &str = "(SELECT v.name FROM series v WHERE v.id = b.series_id)";
const VECTOR: &str =
    "(SELECT e.embedding::vector::real[] FROM book_embeddings e WHERE e.book_id = b.id)";

/// A book that the user rated.
#[derive(sqlx::FromRow)]
struct Rated {
    id: Uuid,
    title: String,
    /// Average of the criteria about the book, the overall rating counting twice.
    rating: f64,
    authors: Vec<String>,
    series: Option<String>,
    tags: Vec<String>,
    vector: Option<Vec<f32>>,
}

impl Rated {
    /// From -1 to 1. The square root brings a 4 closer to a 5 than to a 3.
    fn opinion(&self) -> f64 {
        let opinion = (self.rating - 3.0) / 2.0;
        opinion.abs().sqrt().copysign(opinion)
    }
}

#[derive(Serialize, sqlx::FromRow)]
pub struct Candidate {
    pub id: Uuid,
    library_id: Uuid,
    title: String,
    authors: Vec<String>,
    has_cover: bool,
    #[serde(skip)]
    series: Option<String>,
    #[serde(skip)]
    series_index: f64,
    #[serde(skip)]
    tags: Vec<String>,
    #[serde(skip)]
    vector: Option<Vec<f32>>,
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
pub struct Suggestion {
    #[serde(flatten)]
    pub book: Candidate,
    pub reason: Link,
    pub because: Because,
}

#[derive(Serialize)]
pub struct Suggestions {
    pub results: Vec<Suggestion>,
    /// Books that the user rated, and those that they liked.
    pub rated: usize,
    pub liked: usize,
}

/// Recommends books of `libraries` to a user.
pub async fn suggest(
    pool: &PgPool,
    user: Uuid,
    libraries: &[Uuid],
    limit: usize,
) -> sqlx::Result<Suggestions> {
    // Those of libraries that the user has lost count no more: the reasons would
    // name books that they cannot open.
    let mut rated: Vec<Rated> = sqlx::query_as(&format!(
        "SELECT b.id, b.title, a.rating, {AUTHORS} AS authors, {SERIES} AS series, \
         {TAGS} AS tags, {VECTOR} AS vector \
         FROM (SELECT book_id, max(updated_at) AS at, \
                 (sum(rating * CASE criterion WHEN 'overall' THEN 2 ELSE 1 END)::float8 \
                  / sum(CASE criterion WHEN 'overall' THEN 2 ELSE 1 END)) AS rating \
               FROM appreciations WHERE user_id = $1 AND criterion <> 'ebook' \
               GROUP BY book_id) a \
         JOIN books b ON b.id = a.book_id \
         JOIN library_members m ON m.library_id = b.library_id AND m.user_id = $1 \
         WHERE b.deleted_at IS NULL ORDER BY abs(a.rating - 3) DESC, a.at DESC, b.id LIMIT $2"
    ))
    .bind(user)
    .bind(MAX_OPINIONS as i64)
    .fetch_all(pool)
    .await?;
    for book in &mut rated {
        normalize(&mut book.vector);
    }
    let liked: Vec<usize> = (0..rated.len())
        .filter(|&i| rated[i].opinion() > 0.0)
        .collect();
    let mut found = Suggestions {
        results: Vec::new(),
        rated: rated.len(),
        liked: liked.len(),
    };
    if liked.is_empty() || libraries.is_empty() {
        return Ok(found);
    }

    let interests = Interests::new(&rated, &liked);
    let subjects = subjects(pool, libraries, &rated).await?;
    let known = known(pool, user).await?;
    let mut candidates = candidates(pool, user, libraries, &rated, &interests).await?;
    candidates.retain(|c| !known.has(&c.title, &c.authors, c.volume()));
    let usual = usual_similarity(pool, libraries).await?;

    // Some hundred thousand comparisons.
    found.results = tokio::task::spawn_blocking(move || {
        let taste = Taste::new(&rated, subjects, usual);
        let judged = candidates
            .into_iter()
            .filter_map(|book| taste.judge(&book).map(|opinion| (book, opinion)))
            .collect();
        choose(judged, &rated, &interests, limit)
    })
    .await
    .map_err(|e| sqlx::Error::Io(std::io::Error::other(e)))?;
    Ok(found)
}

impl Candidate {
    fn volume(&self) -> Option<f64> {
        self.series.as_ref().map(|_| self.series_index)
    }
}

/// Books that a user read, rated or refused, in any library: another copy is not
/// news to them.
#[derive(Default)]
struct Known(HashMap<String, Vec<Option<f64>>>);

impl Known {
    fn key(title: &str, authors: &[String]) -> Option<String> {
        let author = Field::Authors.key(authors.first()?);
        Some(format!("{}\n{author}", Field::Tags.key(title)))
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

async fn known(pool: &PgPool, user: Uuid) -> sqlx::Result<Known> {
    let books: Vec<(String, Vec<String>, Option<f64>)> = sqlx::query_as(&format!(
        "SELECT b.title, {AUTHORS}, CASE WHEN b.series_id IS NOT NULL THEN b.series_index END \
         FROM books b WHERE b.id IN ( \
           SELECT book_id FROM reading_status WHERE user_id = $1 \
           UNION SELECT book_id FROM appreciations WHERE user_id = $1 AND criterion <> 'ebook' \
           UNION SELECT book_id FROM dismissals WHERE user_id = $1)"
    ))
    .bind(user)
    .fetch_all(pool)
    .await?;
    let mut known = Known::default();
    for (title, authors, volume) in books {
        known.add(&title, &authors, volume);
    }
    Ok(known)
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

/// Books worth comparing: close to an interest, or with an author, a series or a
/// subject in common with a book that the user liked. One by series, the next to
/// read.
async fn candidates(
    pool: &PgPool,
    user: Uuid,
    libraries: &[Uuid],
    rated: &[Rated],
    interests: &Interests,
) -> sqlx::Result<Vec<Candidate>> {
    let mut found: Vec<(Uuid, Option<Uuid>)> = Vec::new();
    let mut tx = pool.begin().await?;
    // Go on through the index until enough books are found.
    sqlx::query(
        "SELECT set_config('hnsw.iterative_scan', 'relaxed_order', true), \
         set_config('statement_timeout', '5s', true)",
    )
    .execute(&mut *tx)
    .await?;
    for centre in &interests.centres {
        found.extend(
            sqlx::query_as::<_, (Uuid, Option<Uuid>)>(&format!(
                "SELECT b.id, b.series_id FROM book_embeddings e JOIN books b ON b.id = e.book_id \
                 WHERE {FRESH} ORDER BY e.embedding <=> $3::halfvec LIMIT $4"
            ))
            .bind(libraries)
            .bind(user)
            .bind(embed::to_pg(centre))
            .bind(NEAR)
            .fetch_all(&mut *tx)
            .await?,
        );
    }
    tx.commit().await?;

    let liked = || rated.iter().filter(|r| r.opinion() > 0.0);
    for (names, join) in [
        (
            both_orders(lowercase(liked().flat_map(|r| &r.authors))),
            "authors v JOIN book_authors l ON l.author_id = v.id JOIN books b ON b.id = l.book_id",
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
            sqlx::query_as::<_, (Uuid, Option<Uuid>)>(&format!(
                "SELECT b.id, b.series_id FROM {join} \
                 WHERE v.library_id = ANY($1) AND lower(v.name) = ANY($3) AND {FRESH} \
                 GROUP BY b.id ORDER BY count(*) DESC, b.added_at DESC, b.id LIMIT $4"
            ))
            .bind(libraries)
            .bind(user)
            .bind(names)
            .bind(SAME)
            .fetch_all(pool)
            .await?,
        );
    }

    // The volume after the last one that the user knows, else the first one.
    let series: HashSet<Uuid> = found.iter().filter_map(|(_, series)| *series).collect();
    let volumes: Vec<Uuid> = sqlx::query_scalar(&format!(
        "SELECT DISTINCT ON (b.series_id) b.id FROM books b \
         WHERE {FRESH} AND b.series_id = ANY($3) \
         ORDER BY b.series_id, b.series_index <= COALESCE(( \
             SELECT max(k.series_index) FROM books k WHERE k.series_id = b.series_id AND ( \
               EXISTS (SELECT 1 FROM reading_status s WHERE s.book_id = k.id AND s.user_id = $2) \
               OR EXISTS (SELECT 1 FROM appreciations a \
                 WHERE a.book_id = k.id AND a.user_id = $2 AND a.criterion <> 'ebook')) \
           ), '-infinity'), b.series_index, b.id"
    ))
    .bind(libraries)
    .bind(user)
    .bind(series.into_iter().collect::<Vec<_>>())
    .fetch_all(pool)
    .await?;
    let alone = found.iter().filter(|(_, series)| series.is_none());
    let books: Vec<Uuid> = alone.map(|(book, _)| *book).chain(volumes).collect();

    let mut books: Vec<Candidate> = sqlx::query_as(&format!(
        "SELECT b.id, b.library_id, b.title, b.has_cover, b.series_index, \
         {AUTHORS} AS authors, {SERIES} AS series, {TAGS} AS tags, {VECTOR} AS vector \
         FROM books b WHERE b.id = ANY($1) ORDER BY b.added_at DESC, b.id"
    ))
    .bind(books)
    .fetch_all(pool)
    .await?;
    for book in &mut books {
        normalize(&mut book.vector);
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
    subjects: HashMap<String, f64>,
    usual: (f64, f64),
}

impl<'a> Taste<'a> {
    fn new(rated: &'a [Rated], subjects: HashMap<String, f64>, usual: (f64, f64)) -> Self {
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

    /// Nothing if no book that the user liked speaks for this one.
    fn judge(&self, book: &Candidate) -> Option<Opinion> {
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
            Some((liking.value(), name, liking.best?))
        });
        if let Some((value, name, best)) = authors.max_by(|a, b| a.0.total_cmp(&b.0)) {
            if value > 0.0 {
                links.push((0.8 * value, Link::Author { name: name.clone() }, best));
            } else {
                against -= 0.8 * value;
            }
        }

        let mut tags: Vec<(f64, &String, usize)> = book
            .tags
            .iter()
            .filter_map(|name| {
                let key = Field::Tags.key(name);
                let liking = self.tags.get(&key)?;
                let weight = self.subjects.get(&key).copied().unwrap_or(0.0);
                Some((liking.value() * weight, name, liking.best?))
            })
            .collect();
        tags.sort_by(|a, b| b.0.total_cmp(&a.0));
        let value = 0.7 * tags.iter().map(|t| t.0).sum::<f64>().clamp(-1.0, 1.0);
        if value > 0.0 {
            let names = tags.iter().filter(|t| t.0 > 0.0).take(3);
            let names = names.map(|t| t.1.clone()).collect();
            links.push((value, Link::Tags { names }, tags[0].2));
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
fn choose(
    judged: Vec<(Candidate, Opinion)>,
    rated: &[Rated],
    interests: &Interests,
    limit: usize,
) -> Vec<Suggestion> {
    struct Choice {
        book: Candidate,
        opinion: Opinion,
        interest: Option<usize>,
        author: Option<String>,
    }
    let mut choices: Vec<Choice> = judged
        .into_iter()
        .map(|(book, opinion)| Choice {
            interest: interests.of.get(&opinion.because).copied(),
            author: book.authors.first().map(|name| Field::Authors.key(name)),
            book,
            opinion,
        })
        .collect();
    let mut chosen = Vec::new();
    let mut seen = Known::default();
    while chosen.len() < limit {
        let best = choices
            .iter()
            .enumerate()
            .max_by(|(_, a), (_, b)| a.opinion.score.total_cmp(&b.opinion.score));
        let Some((best, _)) = best else { break };
        let best = choices.swap_remove(best);
        let (book, opinion) = (best.book, best.opinion);
        // The same book may be in several libraries.
        if seen.has(&book.title, &book.authors, book.volume()) {
            continue;
        }
        seen.add(&book.title, &book.authors, book.volume());
        for other in &mut choices {
            if other.interest == best.interest {
                other.opinion.score *= 0.6;
            }
            if other.author.is_some() && other.author == best.author {
                other.opinion.score *= 0.6;
            }
        }
        let because = &rated[opinion.because];
        chosen.push(Suggestion {
            book,
            reason: opinion.link,
            because: Because {
                id: because.id,
                title: because.title.clone(),
                rating: (because.rating * 10.0).round() / 10.0,
            },
        });
    }
    chosen
}
