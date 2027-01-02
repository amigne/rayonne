//! Helpers for tests that go through the HTTP API with a real database.
//!
//! Use them with `#[sqlx::test]`, which creates a migrated database per test.
//! They need `DATABASE_URL` to point to a PostgreSQL server with pgvector.

use std::sync::Arc;

use axum::body::Body;
use axum::http::{header, request::Builder, HeaderMap, Request, StatusCode};
use axum::response::Response;
use axum::Router;
use http_body_util::BodyExt;
use serde_json::{json, Value};
use sqlx::PgPool;
use tower::ServiceExt;
use uuid::Uuid;

use crate::calibre_dir::CalibreDir;
use crate::config::Programs;
use crate::sealed::RecoveryPublicKey;
use crate::settings::Settings;
use crate::storage::{EncryptedStore, LocalStore, ObjectStore};

pub const MASTER_KEY: [u8; 32] = [7; 32];

pub struct TestApp {
    pub pool: PgPool,
    pub router: Router,
    pub store: Arc<EncryptedStore>,
    pub dir: std::path::PathBuf,
}

/// What the program writes to its log, kept for a test.
#[derive(Clone, Default)]
pub struct Log(Arc<std::sync::Mutex<Vec<u8>>>);

impl Log {
    /// Until the guard is dropped.
    pub fn start() -> (Self, tracing::subscriber::DefaultGuard) {
        let log = Self::default();
        let writer = log.clone();
        let subscriber = tracing_subscriber::fmt()
            .with_max_level(tracing::Level::TRACE)
            .with_writer(move || writer.clone())
            .finish();
        (log, tracing::subscriber::set_default(subscriber))
    }

    pub fn text(&self) -> String {
        String::from_utf8(self.0.lock().unwrap().clone()).unwrap()
    }
}

impl std::io::Write for Log {
    fn write(&mut self, text: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().write(text)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Session token of a test user. An empty one is not sent.
pub struct Token(pub String);

impl TestApp {
    pub fn new(pool: PgPool) -> Self {
        Self::with_recovery(pool, None)
    }

    pub fn with_recovery(pool: PgPool, recovery: Option<RecoveryPublicKey>) -> Self {
        let dir = std::env::temp_dir().join(format!("rayonne-test-{}", Uuid::new_v4()));
        let backend = Box::new(LocalStore::new(&dir).unwrap());
        Self::build(
            pool,
            dir,
            EncryptedStore::new(backend, MASTER_KEY, recovery),
            None,
        )
    }

    /// Replaces the file of a book by the same, in the format of the first versions.
    pub async fn store_in_one_piece(&self, book: Uuid, content: &[u8]) {
        let key: String =
            sqlx::query_scalar("SELECT object_key FROM book_formats WHERE book_id = $1")
                .bind(book)
                .fetch_one(&self.pool)
                .await
                .unwrap();
        let object = crate::sealed::seal_v1(&MASTER_KEY, content).unwrap();
        std::fs::write(self.dir.join(key), object).unwrap();
    }

    /// With a folder of the server for the imports from Calibre.
    pub fn with_calibre_dir(pool: PgPool, calibre: &std::path::Path) -> Self {
        let dir = std::env::temp_dir().join(format!("rayonne-test-{}", Uuid::new_v4()));
        let backend = Box::new(LocalStore::new(&dir).unwrap());
        let store = EncryptedStore::new(backend, MASTER_KEY, None);
        Self::build(pool, dir, store, Some(CalibreDir::new(calibre).unwrap()))
    }

    /// With another place than the local disk for the files.
    pub fn with_storage(pool: PgPool, backend: Box<dyn ObjectStore>) -> Self {
        let store = EncryptedStore::new(backend, MASTER_KEY, None);
        Self::build(
            pool,
            std::env::temp_dir().join("rayonne-test-unused"),
            store,
            None,
        )
    }

    fn build(
        pool: PgPool,
        dir: std::path::PathBuf,
        store: EncryptedStore,
        calibre_dir: Option<CalibreDir>,
    ) -> Self {
        Self::build_with(pool, dir, store, calibre_dir, Programs::default())
    }

    /// With other limits for programs.
    pub fn with_programs(pool: PgPool, programs: Programs) -> Self {
        let dir = std::env::temp_dir().join(format!("rayonne-test-{}", Uuid::new_v4()));
        let backend = Box::new(LocalStore::new(&dir).unwrap());
        let store = EncryptedStore::new(backend, MASTER_KEY, None);
        Self::build_with(pool, dir, store, None, programs)
    }

    fn build_with(
        pool: PgPool,
        dir: std::path::PathBuf,
        store: EncryptedStore,
        calibre_dir: Option<CalibreDir>,
        programs: Programs,
    ) -> Self {
        let store = Arc::new(store);
        let settings = Arc::new(Settings::new(pool.clone(), MASTER_KEY));
        let router = crate::routes::router(
            pool.clone(),
            store.clone(),
            settings,
            Arc::default(),
            1024 * 1024,
            calibre_dir,
            programs,
        );
        Self {
            pool,
            router,
            store,
            dir,
        }
    }

    /// Creates a signed-in user without any library.
    pub async fn user(&self) -> Token {
        self.create_user().await.1
    }

    async fn create_user(&self) -> (Uuid, Token) {
        let token = Uuid::new_v4().to_string();
        let id = sqlx::query_scalar(
            "INSERT INTO users (email, password_hash) VALUES ($1, 'unused') RETURNING id",
        )
        .bind(format!("{token}@example.org"))
        .fetch_one(&self.pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO sessions (token_hash, user_id, expires_at) \
             VALUES ($1, $2, now() + interval '1 hour')",
        )
        .bind(crate::auth::token_hash(&token))
        .bind(id)
        .execute(&self.pool)
        .await
        .unwrap();
        (id, Token(token))
    }

    /// Gives a program these rights, or those of an old token: all of them.
    pub async fn program(
        &self,
        owner: &Token,
        rights: Option<&[&str]>,
        libraries: Option<&[Uuid]>,
    ) -> Token {
        let choice = json!({
            "name": "Script", "rights": rights.unwrap_or(&["catalogue"]), "libraries": libraries,
        });
        let new = self.post_json(owner, "/tokens", choice).await;
        if rights.is_none() {
            sqlx::query("UPDATE api_tokens SET rights = NULL WHERE id = $1::uuid")
                .bind(new["id"].as_str())
                .execute(&self.pool)
                .await
                .unwrap();
        }
        Token(new["token"].as_str().unwrap().to_string())
    }

    pub async fn library(&self) -> Uuid {
        sqlx::query_scalar("INSERT INTO libraries (name) VALUES ('Test') RETURNING id")
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }

    /// Creates a signed-in user who is a member of `library`.
    pub async fn member(&self, library: Uuid, role: &str, can_download: bool) -> Token {
        let (id, token) = self.create_user().await;
        sqlx::query(
            "INSERT INTO library_members (user_id, library_id, role, can_download) \
             VALUES ($1, $2, $3::library_role, $4)",
        )
        .bind(id)
        .bind(library)
        .bind(role)
        .bind(can_download)
        .execute(&self.pool)
        .await
        .unwrap();
        token
    }

    /// Gives someone a role in a library, or another one.
    pub async fn join(&self, library: Uuid, who: &Token, role: &str, can_download: bool) {
        let id = self.get_json(who, "/me").await["id"].clone();
        sqlx::query(
            "INSERT INTO library_members (user_id, library_id, role, can_download) \
             VALUES ($1::uuid, $2, $3::library_role, $4) ON CONFLICT (user_id, library_id) \
             DO UPDATE SET role = EXCLUDED.role, can_download = EXCLUDED.can_download",
        )
        .bind(id.as_str().unwrap())
        .bind(library)
        .bind(role)
        .bind(can_download)
        .execute(&self.pool)
        .await
        .unwrap();
    }

    /// Creates a book with one stored file.
    pub async fn book(&self, library: Uuid, format: &str, content: &[u8]) -> Uuid {
        let book: Uuid = sqlx::query_scalar(
            "INSERT INTO books (library_id, title) VALUES ($1, 'Test book') RETURNING id",
        )
        .bind(library)
        .fetch_one(&self.pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO book_formats (book_id, format, original_name, object_key) \
             VALUES ($1, $2, 'test', $3)",
        )
        .bind(book)
        .bind(format)
        .bind(self.store.store(content).unwrap())
        .execute(&self.pool)
        .await
        .unwrap();
        book
    }

    /// Sends a GET request to a path below `/api`.
    pub async fn get(&self, who: &Token, path: &str) -> (StatusCode, Vec<u8>) {
        self.send(who, Request::get(format!("/api{path}")), Body::empty())
            .await
    }

    /// Same as [`Self::get`], with headers in the request and in the answer.
    pub async fn get_with(
        &self,
        who: &Token,
        path: &str,
        headers: &[(&str, &str)],
    ) -> (StatusCode, HeaderMap, Vec<u8>) {
        let mut request = Request::get(format!("/api{path}"));
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        self.exchange(who, request, Body::empty()).await
    }

    /// Sends any text as JSON to a path below `/api`.
    pub async fn raw(
        &self,
        who: &Token,
        method: axum::http::Method,
        path: &str,
        body: &str,
    ) -> (StatusCode, Vec<u8>) {
        let request = Request::builder()
            .method(method)
            .uri(format!("/api{path}"))
            .header(header::CONTENT_TYPE, "application/json");
        self.send(who, request, Body::from(body.to_string())).await
    }

    /// Headers of the answer to anyone, for any path.
    pub async fn headers(&self, path: &str) -> HeaderMap {
        let request = Request::get(path).body(Body::empty()).unwrap();
        let answer = self.router.clone().oneshot(request).await.unwrap();
        answer.headers().clone()
    }

    /// Sends a JSON POST request to a path below `/api`.
    pub async fn post(&self, who: &Token, path: &str, body: Value) -> StatusCode {
        let request =
            Request::post(format!("/api{path}")).header(header::CONTENT_TYPE, "application/json");
        self.send(who, request, Body::from(body.to_string()))
            .await
            .0
    }

    /// Same as [`Self::post`], for the answer.
    pub async fn post_json(&self, who: &Token, path: &str, body: Value) -> Value {
        let (status, answer) = self.post_any(who, path, body).await;
        assert_eq!(status, StatusCode::OK, "{path}");
        answer
    }

    /// Same as [`Self::post`], for the status and the answer.
    pub async fn post_any(&self, who: &Token, path: &str, body: Value) -> (StatusCode, Value) {
        let request =
            Request::post(format!("/api{path}")).header(header::CONTENT_TYPE, "application/json");
        let (status, answer) = self.send(who, request, Body::from(body.to_string())).await;
        (status, serde_json::from_slice(&answer).unwrap())
    }

    /// Any request below `/api`, whose body is JSON unless it is null.
    pub async fn any(
        &self,
        who: &Token,
        method: &str,
        path: &str,
        body: Value,
    ) -> (StatusCode, Value) {
        let request = Request::builder().method(method).uri(format!("/api{path}"));
        let (request, body) = match body {
            Value::Null => (request, Body::empty()),
            body => (
                request.header(header::CONTENT_TYPE, "application/json"),
                Body::from(body.to_string()),
            ),
        };
        let (status, body) = self.send(who, request, body).await;
        (status, serde_json::from_slice(&body).unwrap_or_default())
    }

    /// Sends a JSON PATCH request to a path below `/api`.
    pub async fn patch(&self, who: &Token, path: &str, body: Value) -> StatusCode {
        let request =
            Request::patch(format!("/api{path}")).header(header::CONTENT_TYPE, "application/json");
        self.send(who, request, Body::from(body.to_string()))
            .await
            .0
    }

    /// Same as [`Self::patch`], for the status and the answer.
    pub async fn patch_any(&self, who: &Token, path: &str, body: Value) -> (StatusCode, Value) {
        let request =
            Request::patch(format!("/api{path}")).header(header::CONTENT_TYPE, "application/json");
        let (status, answer) = self.send(who, request, Body::from(body.to_string())).await;
        (status, serde_json::from_slice(&answer).unwrap())
    }

    /// Sends raw bytes in a PUT request to a path below `/api`.
    pub async fn put_bytes(&self, who: &Token, path: &str, body: &[u8]) -> StatusCode {
        let request = Request::put(format!("/api{path}"));
        self.send(who, request, Body::from(body.to_vec())).await.0
    }

    /// Sends a JSON PUT request to a path below `/api`.
    pub async fn put_json(&self, who: &Token, path: &str, body: Value) -> StatusCode {
        let request =
            Request::put(format!("/api{path}")).header(header::CONTENT_TYPE, "application/json");
        self.send(who, request, Body::from(body.to_string()))
            .await
            .0
    }

    /// Sends a DELETE request to a path below `/api`.
    pub async fn delete(&self, who: &Token, path: &str) -> StatusCode {
        let request = Request::delete(format!("/api{path}"));
        self.send(who, request, Body::empty()).await.0
    }

    /// Sends a DELETE request with a JSON body, and gives the JSON answer.
    pub async fn delete_json(&self, who: &Token, path: &str, body: Value) -> (StatusCode, Value) {
        let method = axum::http::Method::DELETE;
        let (status, answer) = self.raw(who, method, path, &body.to_string()).await;
        (status, serde_json::from_slice(&answer).unwrap())
    }

    /// Number of objects in storage.
    pub fn stored_objects(&self) -> usize {
        std::fs::read_dir(&self.dir).unwrap().count()
    }

    /// From now on, the first `times` changes of this kind fail with this code of PostgreSQL.
    /// `change` is such as `UPDATE ON books FOR EACH ROW WHEN (NEW.title = 'x')`.
    pub async fn fail(&self, change: &str, code: &str, times: u32) {
        let name = format!("fail_{}", Uuid::new_v4().simple());
        // What a sequence counts stays when the transaction is undone.
        let sql = format!(
            "CREATE SEQUENCE {name}; \
             CREATE FUNCTION {name}() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN \
               IF nextval('{name}') <= {times} THEN \
                 RAISE EXCEPTION 'a failure of the tests' USING ERRCODE = '{code}'; \
               END IF; \
               RETURN COALESCE(NEW, OLD); \
             END $$; \
             CREATE TRIGGER {name} BEFORE {change} EXECUTE FUNCTION {name}()"
        );
        sqlx::raw_sql(sqlx::AssertSqlSafe(sql))
            .execute(&self.pool)
            .await
            .unwrap();
    }

    /// Removes the files that were replaced, once the exports of other tests are over.
    pub async fn remove_replaced(&self) {
        let left = "SELECT count(*) FROM discarded_files WHERE removable_at <= now()";
        for _ in 0..100 {
            crate::discarded::remove(&self.pool, &self.store)
                .await
                .unwrap();
            let left: i64 = sqlx::query_scalar(left)
                .fetch_one(&self.pool)
                .await
                .unwrap();
            if left == 0 {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
    }

    /// Uploads a file as a new book.
    pub async fn upload(
        &self,
        who: &Token,
        library: Uuid,
        name: &str,
        content: &[u8],
    ) -> StatusCode {
        let path = format!("/libraries/{library}/books");
        self.send_file(who, &path, name, content).await.0
    }

    /// Sends a file in a form.
    pub async fn send_file(
        &self,
        who: &Token,
        path: &str,
        name: &str,
        content: &[u8],
    ) -> (StatusCode, Value) {
        let mut body = format!(
            "--boundary\r\nContent-Disposition: form-data; name=\"file\"; \
             filename=\"{name}\"\r\n\r\n"
        )
        .into_bytes();
        body.extend_from_slice(content);
        body.extend_from_slice(b"\r\n--boundary--\r\n");
        let request = Request::post(format!("/api{path}")).header(
            header::CONTENT_TYPE,
            "multipart/form-data; boundary=boundary",
        );
        let (status, body) = self.send(who, request, Body::from(body)).await;
        (status, serde_json::from_slice(&body).unwrap_or_default())
    }

    async fn send(&self, who: &Token, request: Builder, body: Body) -> (StatusCode, Vec<u8>) {
        let (status, _, body) = self.exchange(who, request, body).await;
        (status, body)
    }

    /// The answer, whose content is still to be read.
    pub async fn start(&self, who: &Token, request: Builder, body: Body) -> Response {
        let request = match who.0.as_str() {
            "" => request,
            token => request.header(header::AUTHORIZATION, format!("Bearer {token}")),
        };
        let request = request.body(body).unwrap();
        self.router.clone().oneshot(request).await.unwrap()
    }

    pub async fn exchange(
        &self,
        who: &Token,
        request: Builder,
        body: Body,
    ) -> (StatusCode, HeaderMap, Vec<u8>) {
        let (head, body) = self.start(who, request, body).await.into_parts();
        let body = body.collect().await.unwrap().to_bytes();
        (head.status, head.headers, body.to_vec())
    }

    pub async fn get_json(&self, who: &Token, path: &str) -> Value {
        let (status, body) = self.get(who, path).await;
        assert_eq!(status, StatusCode::OK, "{path}");
        serde_json::from_slice(&body).unwrap()
    }
}

impl Drop for TestApp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Creates an image with some content.
pub fn image(format: image::ImageFormat, width: u32, height: u32) -> Vec<u8> {
    let pixels = image::RgbImage::from_fn(width, height, |x, y| {
        image::Rgb([(x / 8) as u8, (y / 8) as u8, 128])
    });
    let mut out = std::io::Cursor::new(Vec::new());
    pixels.write_to(&mut out, format).unwrap();
    out.into_inner()
}

/// Builds a ZIP archive.
pub fn zip(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, content) in files {
        let options = zip::write::SimpleFileOptions::default();
        // Stored when small, so that tests can find and damage the content.
        let options = options.compression_method(if content.len() < 1024 {
            zip::CompressionMethod::Stored
        } else {
            zip::CompressionMethod::Deflated
        });
        zip.start_file(*name, options).unwrap();
        std::io::Write::write_all(&mut zip, content).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

/// Storage in a folder that counts what is asked of it.
pub struct Counted {
    inside: LocalStore,
    counts: Counts,
}

/// Requests, and bytes that were given.
#[derive(Clone, Default)]
pub struct Counts(Arc<(std::sync::atomic::AtomicU64, std::sync::atomic::AtomicU64)>);

struct CountedRead(Box<dyn std::io::Read + Send>, Counts);

/// The name of an object, for tests with only one.
pub const COUNTED_KEY: &str = "0123456789abcdef0123456789abcdef";

impl Counts {
    /// What was asked since the last time.
    pub fn take(&self) -> (u64, u64) {
        let take =
            |n: &std::sync::atomic::AtomicU64| n.swap(0, std::sync::atomic::Ordering::SeqCst);
        (take(&self.0 .0), take(&self.0 .1))
    }
}

impl std::io::Read for CountedRead {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        let size = self.0.read(buffer)?;
        let bytes = &self.1 .0 .1;
        bytes.fetch_add(size as u64, std::sync::atomic::Ordering::SeqCst);
        Ok(size)
    }
}

impl Counted {
    pub fn store() -> (Counts, Arc<EncryptedStore>) {
        let (counts, backend) = Self::backend();
        let store = EncryptedStore::new(backend, MASTER_KEY, None);
        (counts, Arc::new(store))
    }

    pub fn backend() -> (Counts, Box<dyn ObjectStore>) {
        let dir = std::env::temp_dir().join(format!("rayonne-test-{}", Uuid::new_v4()));
        let counts = Counts::default();
        let backend = Self {
            inside: LocalStore::new(&dir).unwrap(),
            counts: counts.clone(),
        };
        (counts, Box::new(backend))
    }

    fn count(&self, read: Box<dyn std::io::Read + Send>) -> Box<dyn std::io::Read + Send> {
        let requests = &self.counts.0 .0;
        requests.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Box::new(CountedRead(read, self.counts.clone()))
    }
}

impl ObjectStore for Counted {
    fn put(&self, key: &str, content: &mut dyn std::io::Read) -> anyhow::Result<()> {
        self.inside.put(key, content)
    }

    fn get(&self, key: &str) -> anyhow::Result<crate::storage::Object> {
        let (read, len) = self.inside.get(key)?;
        Ok((self.count(read), len))
    }

    fn get_range(
        &self,
        key: &str,
        range: std::ops::Range<u64>,
    ) -> anyhow::Result<(Box<dyn std::io::Read + Send>, u64)> {
        let (read, len) = self.inside.get_range(key, range)?;
        Ok((self.count(read), len))
    }

    fn delete(&self, key: &str) -> anyhow::Result<()> {
        self.inside.delete(key)
    }

    fn clean(
        &self,
        before: std::time::SystemTime,
        is_named: &dyn Fn(&str) -> bool,
    ) -> anyhow::Result<usize> {
        self.inside.clean(before, is_named)
    }
}

fn crc32(data: &[u8]) -> [u8; 4] {
    let crc = data.iter().fold(u32::MAX, |crc, byte| {
        (0..8).fold(crc ^ u32::from(*byte), |crc, _| {
            (crc >> 1) ^ (0xEDB8_8320 * (crc & 1))
        })
    });
    (!crc).to_le_bytes()
}

/// Builds an archive of the RAR version before 5, without compression.
pub fn old_rar(files: &[(&str, &[u8])]) -> Vec<u8> {
    /// `rest` is what follows the size of the header.
    fn header(kind: u8, flags: u16, rest: &[u8]) -> Vec<u8> {
        let size = (7 + rest.len()) as u16;
        let sized = [&[kind][..], &flags.to_le_bytes(), &size.to_le_bytes(), rest].concat();
        [&crc32(&sized)[..2], &sized].concat()
    }
    let mut out = b"Rar!\x1a\x07\0".to_vec();
    out.extend(header(0x73, 0, &[0; 6]));
    for (name, content) in files {
        let size = (content.len() as u32).to_le_bytes();
        let fields = [
            &size[..],
            &size,
            &[3],
            &crc32(content),
            &[0; 4],
            &[29, 0x30],
            &(name.len() as u16).to_le_bytes(),
            &0o100_644_u32.to_le_bytes(),
            name.as_bytes(),
        ];
        out.extend(header(0x74, 0x8000, &fields.concat()));
        out.extend(*content);
    }
    out.extend(header(0x7B, 0, &[]));
    out
}

/// Builds a RAR 5 archive without compression.
pub fn rar(files: &[(&str, &[u8])]) -> Vec<u8> {
    rar_with(files, false)
}

/// The same, which can say that its files depend on those before them.
pub fn rar_with(files: &[(&str, &[u8])], is_solid: bool) -> Vec<u8> {
    fn number(mut value: usize) -> Vec<u8> {
        let mut out = Vec::new();
        while value > 0x7F {
            out.push(value as u8 | 0x80);
            value >>= 7;
        }
        out.push(value as u8);
        out
    }
    fn header(fields: &[u8]) -> Vec<u8> {
        let sized = [&number(fields.len())[..], fields].concat();
        [&crc32(&sized)[..], &sized].concat()
    }

    let mut out = b"Rar!\x1a\x07\x01\x00".to_vec();
    out.extend(header(&[1, 0, if is_solid { 4 } else { 0 }]));
    for (name, content) in files {
        let size = number(content.len());
        // File header with a data area; the file has a CRC, is stored, from Unix.
        let fields = [
            &[2, 2][..],
            &size,
            &[4],
            &size,
            &[0],
            &crc32(content),
            &[0, 1],
            &number(name.len()),
            name.as_bytes(),
        ];
        out.extend(header(&fields.concat()));
        out.extend_from_slice(content);
    }
    out.extend(header(&[5, 0, 0]));
    out
}

/// Builds a PDF with one line of text per page.
pub fn pdf(pages: &[&str]) -> Vec<u8> {
    let kids: String = (0..pages.len())
        .map(|i| format!("{} 0 R ", 10 + 2 * i))
        .collect();
    let mut out = format!(
        "%PDF-1.4\n1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj\n\
         2 0 obj<</Type/Pages/Kids[{kids}]/Count {}>>endobj\n\
         3 0 obj<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>endobj\n",
        pages.len()
    );
    for (i, text) in pages.iter().enumerate() {
        let (page, content) = (10 + 2 * i, format!("BT /F1 12 Tf 50 700 Td ({text}) Tj ET"));
        out += &format!(
            "{page} 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 612 792]/Contents {} 0 R\
             /Resources<</Font<</F1 3 0 R>>>>>>endobj\n\
             {} 0 obj<</Length {}>>stream\n{content}\nendstream endobj\n",
            page + 1,
            page + 1,
            content.len()
        );
    }
    (out + "trailer<</Root 1 0 R>>\n%%EOF\n").into_bytes()
}

/// Builds an EPUB with one chapter per text.
pub fn epub(chapters: &[&str]) -> Vec<u8> {
    let numbers = 0..chapters.len();
    let items: String = numbers
        .clone()
        .map(|i| format!("<item id='c{i}' href='c{i}.xhtml'/>"))
        .collect();
    let spine: String = numbers
        .clone()
        .map(|i| format!("<itemref idref='c{i}'/>"))
        .collect();
    let package = format!(
        "<package xmlns='http://www.idpf.org/2007/opf'><manifest>{items}</manifest>\
         <spine>{spine}</spine></package>"
    );
    let names: Vec<String> = numbers.map(|i| format!("c{i}.xhtml")).collect();
    let pages: Vec<String> = chapters
        .iter()
        .map(|text| format!("<html><body><p>{text}</p></body></html>"))
        .collect();
    let mut files: Vec<(&str, &[u8])> = vec![
        (
            "META-INF/container.xml",
            b"<container><rootfile full-path='p.opf'/></container>",
        ),
        ("p.opf", package.as_bytes()),
    ];
    files.extend(
        names
            .iter()
            .zip(&pages)
            .map(|(n, p)| (n.as_str(), p.as_bytes())),
    );
    zip(&files)
}

/// Does all the background work.
pub async fn index(app: &TestApp) -> anyhow::Result<()> {
    let mut texts = crate::indexer::Indexer::new(app.pool.clone(), app.store.clone());
    while texts.next().await? {}
    let settings = Arc::new(Settings::new(app.pool.clone(), MASTER_KEY));
    let mut vectors = crate::vectors::VectorIndexer::new(app.pool.clone(), settings);
    while vectors.next().await? {}
    Ok(())
}

/// Starts a stand-in for the local embeddings server, and uses it in `app`.
/// Texts that share words get close vectors. It refuses texts with the word
/// "refused", and those of more than 1000 characters as being too long. It never
/// answers those with "endless", and a proxy gives up those with "proxied", or finds no server
/// while the first one with "restart" comes.
pub async fn embeddings_server(app: &TestApp) -> tokio::task::JoinHandle<()> {
    use axum::http::HeaderMap;
    use axum::Json;
    use serde_json::json;

    static RESTARTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    async fn embed(headers: HeaderMap, Json(body): Json<Value>) -> (StatusCode, Json<Value>) {
        assert!(!headers.contains_key(header::AUTHORIZATION));
        let texts = body["input"].as_array().unwrap();
        assert_eq!(texts.len(), 1);
        let (prompt, text) = texts[0].as_str().unwrap().split_once(": ").unwrap();
        assert!(prompt.starts_with("Represent the "), "{prompt}");
        if text.contains("endless") {
            std::future::pending::<()>().await;
        }
        if text.contains("proxied") {
            return (StatusCode::GATEWAY_TIMEOUT, Json(Value::Null));
        }
        if text.contains("restart") && !RESTARTED.swap(true, std::sync::atomic::Ordering::SeqCst) {
            return (StatusCode::BAD_GATEWAY, Json(Value::Null));
        }
        if text.contains("refused") {
            return (StatusCode::BAD_REQUEST, Json(json!({ "error": "no" })));
        }
        if text.chars().count() > 1000 {
            let error = json!({ "error": { "type": "exceed_context_size_error" } });
            return (StatusCode::BAD_REQUEST, Json(error));
        }
        let mut vector = vec![0f32; 2048];
        vector[0] = 0.01;
        for word in text.to_lowercase().split(|c: char| !c.is_alphanumeric()) {
            let hash = word
                .bytes()
                .fold(7u32, |h, b| h.wrapping_mul(31).wrapping_add(u32::from(b)));
            if word.len() > 2 {
                vector[1 + hash as usize % 255] += 1.0;
            }
        }
        (
            StatusCode::OK,
            Json(json!({ "data": [{ "embedding": vector }] })),
        )
    }

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    Settings::new(app.pool.clone(), MASTER_KEY)
        .set_text(crate::settings::EMBEDDINGS_URL, Some(&url))
        .await
        .unwrap();
    let router = Router::new().route("/v1/embeddings", axum::routing::post(embed));
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() })
}

/// A page of [`mixed_pdf`].
pub enum Sheet<'a> {
    Text(&'a str),
    /// The whole page is this image.
    Scan(&'a [u8]),
}

/// Builds a PDF with pages of text and pages that are only images.
pub fn mixed_pdf(sheets: &[Sheet]) -> Vec<u8> {
    let kids: String = (0..sheets.len())
        .map(|i| format!("{} 0 R ", 10 + 3 * i))
        .collect();
    let mut out = format!(
        "%PDF-1.4\n1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj\n\
         2 0 obj<</Type/Pages/Kids[{kids}]/Count {}>>endobj\n\
         3 0 obj<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>endobj\n",
        sheets.len()
    )
    .into_bytes();
    for (i, sheet) in sheets.iter().enumerate() {
        let page = 10 + 3 * i;
        let (content, resources, image) = match sheet {
            Sheet::Text(text) => {
                let lines: Vec<&str> = text.split('\n').collect();
                let lines = lines.join(") Tj T* (");
                let content = format!("BT /F1 12 Tf 14 TL 50 700 Td ({lines}) Tj ET");
                (content, "/Font<</F1 3 0 R>>".to_string(), None)
            }
            Sheet::Scan(image) => {
                let image = image::load_from_memory(image).unwrap().into_luma8();
                let resources = format!("/XObject<</I {} 0 R>>", page + 2);
                (
                    "595 0 0 842 0 0 cm /I Do".to_string(),
                    resources,
                    Some(image),
                )
            }
        };
        out.extend_from_slice(
            format!(
                "{page} 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 595 842]/Contents {} 0 R\
                 /Resources<<{resources}>>>>endobj\n\
                 {} 0 obj<</Length {}>>stream\n{content}\nendstream endobj\n",
                page + 1,
                page + 1,
                content.len()
            )
            .as_bytes(),
        );
        if let Some(image) = image {
            let (width, height) = image.dimensions();
            let mut data = std::io::Cursor::new(Vec::new());
            image.write_to(&mut data, image::ImageFormat::Jpeg).unwrap();
            let data = data.into_inner();
            out.extend_from_slice(
                format!(
                    "{} 0 obj<</Type/XObject/Subtype/Image/Width {width}/Height {height}\
                     /ColorSpace/DeviceGray/BitsPerComponent 8/Filter/DCTDecode/Length {}>>\
                     stream\n",
                    page + 2,
                    data.len()
                )
                .as_bytes(),
            );
            out.extend_from_slice(&data);
            out.extend_from_slice(b"\nendstream endobj\n");
        }
    }
    out.extend_from_slice(b"trailer<</Root 1 0 R>>\n%%EOF\n");
    out
}
