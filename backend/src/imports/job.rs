//! Does the work of the imports, one book at a time for each.
//!
//! What is done is written after each file, so that an import goes on from there after a
//! failure or a restart: files of the next book that are in storage are not asked for
//! again, and the name of an object is known before it is stored, so that none is lost.
//!
//! An import never gives up on a source that does not answer: it waits longer and longer,
//! then tries again.

use std::collections::{HashMap, HashSet};
use std::panic::AssertUnwindSafe;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use futures_util::FutureExt;
use reqwest::Url;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::types::Json;
use sqlx::{PgConnection, PgPool};
use tokio::task::JoinSet;
use uuid::Uuid;

use super::place::{Got, Place, Trouble};
use super::Access;
use crate::calibre::{CalibreBook, CalibreFile, CalibreLibrary};
use crate::calibre_dir::CalibreDir;
use crate::error::AppError;
use crate::import::{self, ImportOutcome, Stored};
use crate::poppler::Input;
use crate::routes::edit::MAX_COVER_BYTES;
use crate::storage::{self, EncryptedStore};
use crate::webdav::{self, WebDavSource, MAX_DATABASE_BYTES};
use crate::{apart, audit, complete, nextcloud};

/// Imports that work at the same time.
const AT_ONCE: usize = 3;
/// Times that a file is asked for in a row, if nothing more of it comes.
const TRIES: u32 = 3;
/// Times that a catalogue is opened, if the program stops each time.
const MAX_CATALOGUE_TRIES: i16 = 3;
const FOLDER: &str = "rayonne-import-";
/// How long Nextcloud is asked to delete an app password.
const REVOKE_HOURS: i32 = 48;

/// What depends on the server, and that tests change.
#[derive(Clone)]
pub struct Setup {
    pub calibre_dir: Option<CalibreDir>,
    pub local_hosts: Vec<String>,
    /// Checks and reads the address of a source.
    pub address: fn(&str) -> Result<Url, AppError>,
    pub temporary: PathBuf,
    /// Room that is left to the rest of the server.
    pub reserve: u64,
    /// Between two looks at the database.
    pub poll: Duration,
    /// Between two tries of a file.
    pub again: Duration,
    /// After failures in a row, in seconds.
    pub waits: Vec<f64>,
}

impl Setup {
    pub fn new(calibre_dir: Option<CalibreDir>) -> Self {
        Self {
            calibre_dir,
            local_hosts: webdav::local_hosts(),
            address: webdav::https_url,
            temporary: std::env::temp_dir(),
            reserve: 1 << 30,
            poll: Duration::from_secs(2),
            again: Duration::from_secs(2),
            waits: vec![15.0, 60.0, 120.0, 300.0, 600.0, 900.0],
        }
    }
}

pub struct Importer {
    pool: PgPool,
    store: Arc<EncryptedStore>,
    setup: Setup,
}

#[derive(sqlx::FromRow)]
struct Import {
    id: Uuid,
    library_id: Option<Uuid>,
    user_id: Option<Uuid>,
    source: String,
    address: Option<String>,
    folder: String,
    access: Option<Vec<u8>>,
    only_problems: bool,
    failures: i32,
    refusals: i32,
    catalogue_key: Option<String>,
    done_id: i64,
    current: Option<Json<Current>>,
    books_total: Option<i32>,
    outcome: Json<ImportOutcome>,
    run_id: Option<Uuid>,
}

/// What is known of a book that is being imported.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Current {
    book: i64,
    files: Vec<CurrentFile>,
    problems: Vec<Problem>,
}

#[derive(Clone, Serialize, Deserialize)]
struct CurrentFile {
    #[serde(flatten)]
    file: Stored,
    /// Otherwise, storage may not have it.
    stored: bool,
}

#[derive(Clone, Serialize, Deserialize)]
struct Problem {
    format: Option<String>,
    name: String,
    size: i64,
    reason: String,
}

#[derive(sqlx::FromRow)]
struct Missing {
    id: Uuid,
    book_id: Uuid,
    title: String,
    path: String,
    name: String,
    format: Option<String>,
    size: i64,
}

/// Why an import does not go on now.
#[derive(Debug)]
enum Halt {
    /// It goes on later, at least after this number of seconds.
    Wait(&'static str, u64),
    /// The source refuses the access.
    Refused,
    End(&'static str, Option<&'static str>),
}

/// Whether the person of the import `i` can still import there, in SQL.
const ALLOWED: &str = "EXISTS (SELECT FROM library_members m JOIN users u ON u.id = m.user_id \
     WHERE m.library_id = i.library_id AND m.user_id = i.user_id \
     AND m.role = 'admin' AND u.deactivated_at IS NULL)";

/// Bytes that a file can have. Covers are loaded in memory, unlike the others.
fn most(file: &CalibreFile) -> u64 {
    match file.format {
        Some(_) => u64::MAX,
        None => MAX_COVER_BYTES as u64,
    }
}

impl From<sqlx::Error> for Halt {
    fn from(e: sqlx::Error) -> Self {
        tracing::warn!(error = %e, "an import waits for the database");
        Self::Wait("import_error", 0)
    }
}

impl From<anyhow::Error> for Halt {
    fn from(e: anyhow::Error) -> Self {
        tracing::warn!(error = ?format!("{e:#}"), "an import waits");
        Self::Wait("import_error", 0)
    }
}

impl From<AppError> for Halt {
    fn from(e: AppError) -> Self {
        match e {
            AppError::Rejected(code, _) => Self::Wait(code, 0),
            AppError::Database(e) => e.into(),
            other => anyhow::anyhow!("{other:?}").into(),
        }
    }
}

impl From<Trouble> for Halt {
    fn from(trouble: Trouble) -> Self {
        match trouble {
            Trouble::Refused => Self::Refused,
            Trouble::Limited(seconds) => Self::Wait("source_limit", seconds.unwrap_or(0)),
            Trouble::NoLibrary => Self::Wait("webdav_no_library", 0),
            Trouble::Unreachable | Trouble::Cut | Trouble::Unreadable => {
                Self::Wait("webdav_unreachable", 0)
            }
            Trouble::Local(e) => {
                tracing::warn!(error = %e, "the temporary folder of the imports");
                Self::Wait("import_no_room", 0)
            }
        }
    }
}

impl Importer {
    pub fn new(pool: PgPool, store: Arc<EncryptedStore>, setup: Setup) -> Self {
        Self { pool, store, setup }
    }

    /// Runs for as long as the process.
    pub async fn run(self) {
        let importer = Arc::new(self);
        let working = Arc::new(Mutex::new(HashSet::new()));
        if let Err(e) = importer.clean().await {
            tracing::warn!(error = %e, "removing the temporary files of imports");
        }
        // Apart: a Nextcloud can take its time, and nobody's import waits for it.
        let revoking = async {
            loop {
                if let Err(e) = importer.revoke().await {
                    tracing::warn!(error = %e, "deleting the access of imports");
                }
                tokio::time::sleep(importer.setup.poll).await;
            }
        };
        tokio::join!(revoking, importer.start_all(working));
    }

    async fn start_all(self: &Arc<Self>, working: Arc<Mutex<HashSet<Uuid>>>) {
        let importer = self;
        // They stop with this: another process may go on with the imports.
        let mut works = JoinSet::new();
        loop {
            while works.try_join_next().is_some() {}
            let busy: Vec<Uuid> = working.lock().unwrap().iter().copied().collect();
            match importer.due(&busy).await {
                Ok(mut due) => {
                    let room = AT_ONCE.saturating_sub(busy.len()).min(due.len());
                    let others = due.split_off(room);
                    if let Err(e) = importer.wait_turn(&others).await {
                        tracing::warn!(error = %e, "telling that imports wait");
                    }
                    for id in due {
                        working.lock().unwrap().insert(id);
                        let (importer, working) = (importer.clone(), working.clone());
                        works.spawn(async move {
                            // A panic does not stop the others.
                            let work = AssertUnwindSafe(importer.work(id)).catch_unwind();
                            if work.await.is_err() {
                                tracing::error!(import = %id, "an import was interrupted");
                                tokio::time::sleep(Duration::from_secs(60)).await;
                            }
                            working.lock().unwrap().remove(&id);
                        });
                    }
                }
                Err(e) => tracing::warn!(error = %e, "looking for imports"),
            }
            tokio::time::sleep(importer.setup.poll).await;
        }
    }

    async fn due(&self, busy: &[Uuid]) -> sqlx::Result<Vec<Uuid>> {
        // Those that wait for an access that nobody may give any more end too.
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "UPDATE imports i SET state = 'running', resume_at = now() \
             WHERE state = 'needs_access' AND NOT {ALLOWED}"
        )))
        .execute(&self.pool)
        .await?;
        sqlx::query_scalar(
            "SELECT id FROM imports WHERE state = 'running' AND resume_at <= now() \
             AND id <> ALL($1) ORDER BY stop DESC, resume_at",
        )
        .bind(busy)
        .fetch_all(&self.pool)
        .await
    }

    /// Says why these do not move: others take all the room.
    pub(super) async fn wait_turn(&self, imports: &[Uuid]) -> sqlx::Result<()> {
        sqlx::query(
            "UPDATE imports SET problem = 'import_turn' \
             WHERE id = ANY($1) AND problem IS NULL AND state = 'running'",
        )
        .bind(imports)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Does all that can be done now of the imports that are due.
    #[cfg(test)]
    pub async fn once(&self) {
        for id in self.due(&[]).await.unwrap() {
            self.work(id).await;
        }
        self.revoke().await.unwrap();
    }

    /// Removes the temporary folders of the imports that are over.
    async fn clean(&self) -> anyhow::Result<()> {
        let kept: Vec<Uuid> =
            sqlx::query_scalar("SELECT id FROM imports WHERE state IN ('running', 'needs_access')")
                .fetch_all(&self.pool)
                .await?;
        for entry in std::fs::read_dir(&self.setup.temporary)?.flatten() {
            let name = entry.file_name();
            let id = name.to_str().and_then(|name| name.strip_prefix(FOLDER));
            if let Some(id) = id.and_then(|id| id.parse::<Uuid>().ok()) {
                if !kept.contains(&id) {
                    std::fs::remove_dir_all(entry.path())?;
                }
            }
        }
        Ok(())
    }

    fn folder(&self, import: Uuid) -> PathBuf {
        self.setup.temporary.join(format!("{FOLDER}{import}"))
    }

    async fn work(&self, id: Uuid) {
        let import: Option<Import> = match sqlx::query_as(
            "UPDATE imports SET problem = NULLIF(problem, 'import_turn') \
             WHERE id = $1 AND state = 'running' \
             RETURNING id, library_id, user_id, source, address, folder, access, only_problems, \
             failures, refusals, catalogue_key, done_id, current, books_total, outcome, run_id",
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await
        {
            Ok(import) => import,
            // It is still due.
            Err(e) => return tracing::warn!(error = %e, "reading an import"),
        };
        let Some(import) = import else { return };
        let mut run = Run {
            importer: self,
            is_troubled: import.failures > 0 || import.refusals > 0,
            folder: self.folder(id),
            since: Instant::now(),
            place: None,
            import,
        };
        let halt = match run.go_on().await {
            Ok(()) => Halt::End("done", None),
            Err(halt) => halt,
        };
        if let Err(e) = run.halt(halt).await {
            // As it was: it is tried again at the next look.
            tracing::warn!(error = %e, "writing the state of an import");
        }
    }

    /// Asks each Nextcloud to delete the app passwords of the imports that are over.
    async fn revoke(&self) -> anyhow::Result<()> {
        let all: Vec<(Uuid, Vec<u8>, i32)> = sqlx::query_as(
            "SELECT id, access, revocations FROM imports \
             WHERE access IS NOT NULL AND revoke_at <= now() ORDER BY revoke_at LIMIT 20",
        )
        .fetch_all(&self.pool)
        .await?;
        // Together: one that does not answer must not delay the others.
        let all = all.into_iter().map(|due| self.revoke_one(due));
        for revoked in futures_util::future::join_all(all).await {
            revoked?;
        }
        Ok(())
    }

    async fn revoke_one(&self, (id, sealed, tries): (Uuid, Vec<u8>, i32)) -> sqlx::Result<()> {
        let deleted = match Access::open(&self.store, id, &sealed) {
            Ok(access) => self.delete_password(&access).await,
            Err(e) => {
                tracing::warn!(error = %e, "the access of an import cannot be read");
                false
            }
        };
        sqlx::query(
            "UPDATE imports SET revocations = revocations + 1, \
             revoke_at = now() + make_interval(secs => $3), \
             access = CASE WHEN $2 OR g.over THEN NULL ELSE access END, \
             access_left = access_left OR (NOT $2 AND g.over) \
             FROM (SELECT finished_at < now() - make_interval(hours => $4) AS over \
               FROM imports WHERE id = $1) g WHERE id = $1",
        )
        .bind(id)
        .bind(deleted)
        .bind(self.wait(tries))
        .bind(REVOKE_HOURS)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    async fn delete_password(&self, access: &Access) -> bool {
        let Some(address) = &access.nextcloud else {
            return true;
        };
        let hosts = &self.setup.local_hosts;
        match address.parse() {
            Ok(base) => {
                nextcloud::delete_password(&base, &access.username, &access.password, hosts).await
            }
            Err(_) => false,
        }
    }

    /// Seconds to wait after this number of failures.
    fn wait(&self, failures: i32) -> f64 {
        let waits = &self.setup.waits;
        waits[(failures.max(0) as usize).min(waits.len() - 1)]
    }
}

/// An import that goes on.
struct Run<'a> {
    importer: &'a Importer,
    import: Import,
    folder: PathBuf,
    place: Option<Place>,
    /// Its last tries failed, and the database says so.
    is_troubled: bool,
    /// Until when its time is counted.
    since: Instant,
}

impl Run<'_> {
    fn pool(&self) -> &PgPool {
        &self.importer.pool
    }

    async fn halt(&mut self, halt: Halt) -> sqlx::Result<()> {
        let id = self.import.id;
        self.save_time().await?;
        match halt {
            Halt::Wait(problem, seconds) => {
                let wait = self.importer.wait(self.import.failures);
                sqlx::query(
                    // Someone can have stopped it meanwhile: this is then seen at once.
                    "UPDATE imports SET problem = $2, failures = $4, \
                     resume_at = now() + make_interval(secs => CASE WHEN stop THEN 0 ELSE $3 END) \
                     WHERE id = $1",
                )
                .bind(id)
                .bind(problem)
                // Not more than a day, whatever the source says.
                .bind(wait.max(seconds.min(86_400) as f64))
                .bind(self.import.failures + 1)
                .execute(self.pool())
                .await?;
            }
            // Asked once more: the source can be wrong. More often could lock the account.
            Halt::Refused if self.import.refusals == 0 && self.import.source != "server" => {
                sqlx::query(
                    "UPDATE imports SET problem = 'webdav_unreachable', refusals = 1, \
                     resume_at = now() + make_interval(secs => CASE WHEN stop THEN 0 ELSE $2 END) \
                     WHERE id = $1",
                )
                .bind(id)
                .bind(self.importer.wait(1))
                .execute(self.pool())
                .await?;
            }
            Halt::Refused => {
                // The password of an app can still work: only the folder may be refused.
                let left = match self.import.access.take() {
                    Some(access) if self.import.source == "nextcloud" => {
                        match Access::open(&self.importer.store, id, &access) {
                            Ok(access) => !self.importer.delete_password(&access).await,
                            Err(_) => true,
                        }
                    }
                    _ => false,
                };
                sqlx::query(
                    "UPDATE imports SET problem = 'webdav_refused', \
                     state = CASE WHEN stop THEN 'running' ELSE 'needs_access' END, \
                     resume_at = CASE WHEN stop THEN now() ELSE resume_at END, \
                     access = NULL, access_left = access_left OR $2 WHERE id = $1",
                )
                .bind(id)
                .bind(left)
                .execute(self.pool())
                .await?;
            }
            Halt::End(state, problem) => self.end(state, problem).await?,
        }
        Ok(())
    }

    async fn end(&mut self, state: &str, problem: Option<&str>) -> sqlx::Result<()> {
        let mut tx = self.pool().begin().await?;
        if let Some(Json(current)) = self.import.current.take() {
            for file in current.files {
                discard(&mut tx, &file.file.key).await?;
            }
        }
        if let Some(key) = self.import.catalogue_key.take() {
            discard(&mut tx, &key).await?;
        }
        // Only an app password has to be deleted elsewhere.
        sqlx::query(
            "UPDATE imports SET state = $2, problem = $3, finished_at = now(), current = NULL, \
             title = NULL, catalogue_key = NULL, bytes_current = 0, revoke_at = now(), \
             access = CASE WHEN source = 'nextcloud' THEN access END WHERE id = $1",
        )
        .bind(self.import.id)
        .bind(state)
        .bind(problem)
        .execute(&mut *tx)
        .await?;
        let problems: i64 =
            sqlx::query_scalar("SELECT count(*) FROM import_problems WHERE import_id = $1")
                .bind(self.import.id)
                .fetch_one(&mut *tx)
                .await?;
        let mut details = json!({ "source": self.import.source,
            "books": self.import.outcome.imported, "result": state });
        if problems > 0 {
            details["missing_files"] = problems.into();
        }
        audit::ended(
            &mut tx,
            "library.import_end",
            if state == "failed" {
                "failed"
            } else {
                "success"
            },
            self.import.library_id,
            self.import.user_id,
            details,
        )
        .await?;
        tx.commit().await?;
        std::fs::remove_dir_all(&self.folder).ok();
        Ok(())
    }

    /// Adds the time that was spent since the last time.
    async fn save_time(&mut self) -> sqlx::Result<()> {
        let seconds = self.since.elapsed().as_secs_f64();
        sqlx::query("UPDATE imports SET seconds = seconds + $2 WHERE id = $1")
            .bind(self.import.id)
            .bind(seconds)
            .execute(self.pool())
            .await?;
        self.since = Instant::now();
        Ok(())
    }

    /// Whether the person can still import there, and wants to.
    async fn check(&self) -> Result<Uuid, Halt> {
        let (stop, allowed): (bool, bool) = sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "SELECT i.stop, {ALLOWED} FROM imports i WHERE id = $1"
        )))
        .bind(self.import.id)
        .fetch_one(self.pool())
        .await?;
        if stop {
            return Err(Halt::End("cancelled", None));
        }
        match self.import.library_id.filter(|_| allowed) {
            Some(library) => Ok(library),
            None => Err(Halt::End("cancelled", Some("import_no_right"))),
        }
    }

    /// Connects to the source, and checks its address again.
    async fn connect(&mut self) -> Result<(), Halt> {
        let setup = &self.importer.setup;
        self.place = Some(match (&self.import.address, &self.import.access) {
            (Some(address), Some(access)) => {
                let access = Access::open(&self.importer.store, self.import.id, access);
                // Encrypted with another master key: only the person can give it again.
                let access = access.map_err(|_| Halt::Refused)?;
                let source = WebDavSource {
                    url: address.clone(),
                    username: access.username,
                    password: access.password,
                    remote_path: self.import.folder.clone(),
                };
                let base = (setup.address)(address)?;
                Place::web_dav(base, source, &setup.local_hosts).await?
            }
            (Some(_), None) => return Err(Halt::Refused),
            (None, _) => {
                let dir = setup.calibre_dir.as_ref();
                let dir = dir.ok_or(Halt::End("failed", Some("server_paths_off")))?;
                // A disk that is not there now can come back.
                let folder = dir.existing(&self.import.folder);
                Place::Folder(folder.map_err(|_| Halt::Wait("folder_not_found", 0))?)
            }
        });
        Ok(())
    }

    /// Works to the end, or until something prevents it.
    async fn go_on(&mut self) -> Result<(), Halt> {
        let library = self.check().await?;
        self.connect().await?;
        std::fs::create_dir_all(&self.folder).map_err(Trouble::Local)?;
        if !self.import.only_problems {
            let catalogue = self.catalogue(library).await?;
            self.books(library, &catalogue).await?;
        }
        self.missing_files().await
    }

    /// Reads a catalogue. One that stops the program each time must not stop it for ever.
    async fn open<T: Send + 'static>(
        &self,
        read: impl FnOnce() -> anyhow::Result<T> + Send + 'static,
    ) -> Result<T, Halt> {
        let tries: i16 = sqlx::query_scalar(
            "UPDATE imports SET catalogue_tries = catalogue_tries + 1 WHERE id = $1 \
             RETURNING catalogue_tries",
        )
        .bind(self.import.id)
        .fetch_one(self.pool())
        .await?;
        if tries > MAX_CATALOGUE_TRIES {
            return Err(Halt::End("failed", Some("import_failed")));
        }
        let read = work(read).await;
        sqlx::query("UPDATE imports SET catalogue_tries = 0 WHERE id = $1")
            .bind(self.import.id)
            .execute(self.pool())
            .await?;
        Ok(read?)
    }

    /// The catalogue, always the one of the beginning: the library can change since.
    async fn catalogue(&mut self, library: Uuid) -> Result<CalibreLibrary, Halt> {
        let path = self.folder.join("metadata.db");
        let store = self.importer.store.clone();
        if let (Some(key), Some(_)) = (&self.import.catalogue_key, self.import.books_total) {
            let key = key.clone();
            let folder = self.folder.clone();
            let open = move || -> anyhow::Result<CalibreLibrary> {
                std::io::copy(&mut store.open(&key)?, &mut std::fs::File::create(&path)?)?;
                CalibreLibrary::open(folder)
            };
            return self.open(open).await;
        }

        let limit = MAX_DATABASE_BYTES;
        let failures = self.import.failures;
        let got = self.get("metadata.db", 0, limit, &path).await;
        match got.map_err(|halt| match halt {
            // It was never there.
            Halt::Wait(code @ "webdav_no_library", _) => Halt::End("failed", Some(code)),
            halt => halt,
        })? {
            Ok(()) => {}
            Err("too_large") => return Err(Halt::End("failed", Some("webdav_too_large"))),
            Err(_) => {
                // The folder answers, but not for this file: the waits still get longer.
                self.import.failures = failures;
                return Err(Halt::Wait("webdav_unreachable", 0));
            }
        }
        let folder = self.folder.clone();
        let read = self
            .open(move || Ok(CalibreLibrary::open_chosen(folder)))
            .await?;
        let catalogue = read.map_err(|_| Halt::End("failed", Some("import_failed")))?;

        let key = match &self.import.catalogue_key {
            Some(key) => key.clone(),
            None => EncryptedStore::new_name(),
        };
        sqlx::query("UPDATE imports SET catalogue_key = $2 WHERE id = $1")
            .bind(self.import.id)
            .bind(&key)
            .execute(self.pool())
            .await?;
        self.import.catalogue_key = Some(key.clone());
        self.put(&path, key).await?;

        self.prepare(library, &catalogue).await?;
        let existing = import::existing_uuids(self.pool(), library).await?;
        let new = catalogue.books.iter();
        let new: Vec<_> = new.filter(|b| !existing.contains_key(&b.uuid)).collect();
        let bytes: i64 = new.iter().map(|book| book.size()).sum();
        sqlx::query("UPDATE imports SET books_total = $2, bytes_total = $3 WHERE id = $1")
            .bind(self.import.id)
            .bind(new.len() as i32)
            .bind(bytes)
            .execute(self.pool())
            .await?;
        self.import.books_total = Some(new.len() as i32);
        Ok(catalogue)
    }

    async fn prepare(
        &self,
        library: Uuid,
        catalogue: &CalibreLibrary,
    ) -> Result<HashMap<String, Uuid>, Halt> {
        let prepared = import::prepare(self.pool(), library, catalogue).await;
        prepared.map_err(|e| match e.downcast_ref() {
            Some(e) if is_about_values(e) => {
                // It would fail again.
                tracing::warn!(error = %e, "an import has names that cannot be saved");
                Halt::End("failed", Some("import_failed"))
            }
            _ => e.into(),
        })
    }

    async fn books(&mut self, library: Uuid, catalogue: &CalibreLibrary) -> Result<(), Halt> {
        let columns = self.prepare(library, catalogue).await?;
        let existing = import::existing_uuids(self.pool(), library).await?;
        for book in &catalogue.books {
            if book.id <= self.import.done_id {
                continue;
            }
            if let Some(trashed) = existing.get(&book.uuid) {
                // It can have come another way while its files were being stored.
                self.forget_current().await?;
                self.import.outcome.skip(*trashed);
                self.import.done_id = book.id;
                continue;
            }
            self.check().await?;
            self.book(library, book, &columns).await?;
        }
        // The last ones can be books that were there.
        sqlx::query("UPDATE imports SET done_id = $2, outcome = $3 WHERE id = $1")
            .bind(self.import.id)
            .bind(self.import.done_id)
            .bind(&self.import.outcome)
            .execute(self.pool())
            .await?;
        Ok(())
    }

    /// Removes what is stored of a book that is not to be saved.
    async fn forget_current(&mut self) -> sqlx::Result<()> {
        let Some(Json(current)) = &self.import.current else {
            return Ok(());
        };
        let mut tx = self.pool().begin().await?;
        for file in &current.files {
            discard(&mut tx, &file.file.key).await?;
        }
        sqlx::query("UPDATE imports SET current = NULL, bytes_current = 0 WHERE id = $1")
            .bind(self.import.id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        self.import.current = None;
        Ok(())
    }

    /// Stores the files of a book, then saves it.
    async fn book(
        &mut self,
        library: Uuid,
        book: &CalibreBook,
        columns: &HashMap<String, Uuid>,
    ) -> Result<(), Halt> {
        let current = self.import.current.take().map(|Json(current)| current);
        let mut current = match current {
            Some(current) if current.book == book.id => current,
            _ => Current {
                book: book.id,
                ..Current::default()
            },
        };
        self.keep(&current, Some(&book.title)).await?;

        for file in book.files() {
            let is_same = |format: &Option<String>| *format == file.format;
            let known = current.files.iter().find(|f| is_same(&f.file.format));
            if known.is_some_and(|f| f.stored)
                || current.problems.iter().any(|p| is_same(&p.format))
            {
                continue;
            }
            let path = format!("{}/{}", book.path, file.file_name());
            let to = self.folder.join("file");
            if let Err(reason) = self
                .get(&path, file.size.max(0) as u64, most(&file), &to)
                .await?
            {
                current.problems.push(Problem {
                    format: file.format,
                    name: file.name,
                    size: file.size,
                    reason: reason.to_string(),
                });
                self.keep(&current, None).await?;
                continue;
            }
            let is_comic = matches!(file.format.as_deref(), Some("CBZ" | "CBR"));
            let is_manga = is_comic && book.kind.is_none() && is_manga(&to).await;
            let key = known.map_or_else(EncryptedStore::new_name, |f| f.file.key.clone());
            current.files.retain(|f| f.file.format != file.format);
            current.files.push(CurrentFile {
                file: Stored {
                    format: file.format,
                    name: file.name,
                    key: key.clone(),
                    size: 0,
                    sha256: String::new(),
                    is_manga,
                },
                stored: false,
            });
            self.keep(&current, None).await?;
            let (size, sha256) = self.put(&to, key).await?;
            if let Some(last) = current.files.last_mut() {
                (last.file.size, last.file.sha256, last.stored) = (size, sha256, true);
            }
            self.keep(&current, None).await?;
        }
        self.save(library, book, columns, current).await
    }

    /// Writes what is stored of the next book.
    async fn keep(&mut self, current: &Current, title: Option<&str>) -> sqlx::Result<()> {
        let bytes: i64 = current.files.iter().map(|file| file.file.size).sum();
        self.import.current = Some(Json(current.clone()));
        sqlx::query(
            "UPDATE imports SET current = $2, title = COALESCE($3, title), bytes_current = $4 \
             WHERE id = $1",
        )
        .bind(self.import.id)
        .bind(&self.import.current)
        .bind(title)
        .bind(bytes)
        .execute(self.pool())
        .await?;
        Ok(())
    }

    /// Adds a book whose files are stored, and goes on to the next one, all at once.
    async fn save(
        &mut self,
        library: Uuid,
        book: &CalibreBook,
        columns: &HashMap<String, Uuid>,
        current: Current,
    ) -> Result<(), Halt> {
        let files: Vec<Stored> = current.files.into_iter().map(|f| f.file).collect();
        let mut outcome = self.import.outcome.clone();
        outcome.add(book, &files);
        let mut tx = self.pool().begin().await?;
        let run = match self.import.run_id {
            Some(run) => run,
            None => complete::new_run(&mut *tx, library, "import", None).await?,
        };
        let added = async {
            // What Calibre has is kept: only what is missing is looked for.
            let id = import::import_book(&mut tx, library, book, columns, &files).await?;
            complete::enqueue_new(&mut tx, id, Some(run)).await?;
            Ok::<_, sqlx::Error>(id)
        };
        let (id, run, problems) = match added.await {
            Ok(id) => (Some(id), Some(run), current.problems),
            Err(e) if is_about_values(&e) => {
                // It would fail again. The others can be saved.
                tracing::warn!(error = %e, "an import leaves a book out");
                tx.rollback().await?;
                tx = self.pool().begin().await?;
                for file in &files {
                    discard(&mut tx, &file.key).await?;
                }
                outcome = self.import.outcome.clone();
                let book = Problem {
                    format: None,
                    name: String::new(),
                    size: 0,
                    reason: "not_saved".to_string(),
                };
                (None, self.import.run_id, vec![book])
            }
            Err(e) => return Err(e.into()),
        };
        for problem in problems {
            sqlx::query(
                "INSERT INTO import_problems (import_id, book_id, title, path, name, format, \
                 size, reason, final) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
            )
            .bind(self.import.id)
            .bind(id)
            // Postgres does not take this character, which can be why it was not saved.
            .bind(book.title.replace('\0', ""))
            .bind(book.path.replace('\0', ""))
            .bind(&problem.name)
            .bind(&problem.format)
            .bind(problem.size)
            .bind(&problem.reason)
            .bind(id.is_none())
            .execute(&mut *tx)
            .await?;
        }
        sqlx::query(
            "UPDATE imports SET current = NULL, bytes_current = 0, done_id = $2, outcome = $3, \
             run_id = $4, books_done = books_done + 1, bytes_done = bytes_done + $5, \
             seconds = seconds + $6 WHERE id = $1",
        )
        .bind(self.import.id)
        .bind(book.id)
        .bind(&outcome)
        .bind(run)
        .bind(book.size())
        .bind(self.since.elapsed().as_secs_f64())
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        self.since = Instant::now();
        self.import.current = None;
        self.import.done_id = book.id;
        self.import.run_id = run;
        self.import.outcome = outcome;
        Ok(())
    }

    /// Asks once more for the files that were missing or did not come.
    async fn missing_files(&mut self) -> Result<(), Halt> {
        loop {
            self.check().await?;
            let missing: Option<Missing> = sqlx::query_as(
                "SELECT id, book_id, title, path, name, format, size FROM import_problems \
                 WHERE import_id = $1 AND NOT final AND book_id IS NOT NULL ORDER BY id LIMIT 1",
            )
            .bind(self.import.id)
            .fetch_optional(self.pool())
            .await?;
            let Some(missing) = missing else {
                return Ok(());
            };
            self.missing_file(missing).await?;
        }
    }

    async fn missing_file(&mut self, missing: Missing) -> Result<(), Halt> {
        let file = crate::calibre::CalibreFile {
            format: missing.format.clone(),
            name: missing.name.clone(),
            size: missing.size,
        };
        let path = format!("{}/{}", missing.path, file.file_name());
        let to = self.folder.join("file");
        // As for a book, so that it is not lost if the server stops.
        let known = self.import.current.as_ref();
        let known = known.and_then(|c| Some(c.files.first()?.file.key.clone()));
        if let Err(reason) = self
            .get(&path, file.size.max(0) as u64, most(&file), &to)
            .await?
        {
            // At once: a later try would give a book this file, which will be deleted.
            self.forget_current().await?;
            sqlx::query("UPDATE import_problems SET final = true, reason = $2 WHERE id = $1")
                .bind(missing.id)
                .bind(reason)
                .execute(self.pool())
                .await?;
            return Ok(());
        }
        let key = known.unwrap_or_else(EncryptedStore::new_name);
        let mut stored = Stored {
            format: missing.format,
            name: missing.name,
            key: key.clone(),
            size: 0,
            sha256: String::new(),
            is_manga: false,
        };
        let mut current = Current::default();
        current.files.push(CurrentFile {
            file: stored.clone(),
            stored: false,
        });
        self.keep(&current, Some(&missing.title)).await?;
        (stored.size, stored.sha256) = self.put(&to, key).await?;

        let mut tx = self.pool().begin().await?;
        let mut outcome = self.import.outcome.clone();
        // Locked, so that it does not move to another library now.
        let is_there: Option<Uuid> =
            sqlx::query_scalar("SELECT id FROM books WHERE id = $1 AND library_id = $2 FOR UPDATE")
                .bind(missing.book_id)
                .bind(self.import.library_id)
                .fetch_optional(&mut *tx)
                .await?;
        // Someone may have given it one in the meantime.
        let added = match is_there {
            Some(book) => import::add_file(&mut tx, book, &stored).await?,
            None => false,
        };
        match added {
            true => outcome.add_file(&stored),
            false => discard(&mut tx, &stored.key).await?,
        }
        // The report still names the file that a book lacks after it moved.
        sqlx::query("DELETE FROM import_problems WHERE id = $1 AND book_id IS NOT NULL")
            .bind(missing.id)
            .execute(&mut *tx)
            .await?;
        sqlx::query(
            "UPDATE imports SET current = NULL, bytes_current = 0, outcome = $2 WHERE id = $1",
        )
        .bind(self.import.id)
        .bind(&outcome)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        self.import.current = None;
        self.import.outcome = outcome;
        Ok(())
    }

    /// Gets a file from the source, or tells why it cannot be had while others can.
    async fn get(
        &mut self,
        path: &str,
        size: u64,
        limit: u64,
        to: &Path,
    ) -> Result<Result<(), &'static str>, Halt> {
        let reserve = self.importer.setup.reserve;
        let is_full =
            |room: Option<u64>| room.is_some_and(|room| room < reserve.saturating_add(size));
        if size > limit {
            return Ok(Err("too_large"));
        }
        if is_full(storage::room(&self.folder)) {
            return Err(Halt::Wait("import_no_room", 0));
        }
        if is_full(self.importer.store.room()) {
            return Err(Halt::Wait("import_storage_full", 0));
        }
        let (mut tries, mut best) = (0, 0);
        loop {
            let came = AtomicU64::new(0);
            let trouble = match self.follow(path, to, limit, &came).await? {
                Ok(Got::File) => return Ok(Ok(())),
                Ok(Got::TooLarge) => return Ok(Err("too_large")),
                Ok(Got::Missing) => {
                    self.place()?.check().await?;
                    self.works().await?;
                    return Ok(Err("missing"));
                }
                Err(trouble @ Trouble::Limited(_)) => {
                    // Some answer this for a file that they cannot read. It is only waited for
                    // a few times, unless the catalogue cannot be had either.
                    if self.import.failures + 1 < TRIES as i32 {
                        return Err(trouble.into());
                    }
                    self.place()?.check().await?;
                    self.works().await?;
                    return Ok(Err("unreadable"));
                }
                Err(trouble @ Trouble::Local(_)) => return Err(trouble.into()),
                Err(trouble) => trouble,
            };
            let came = came.into_inner();
            tries = if came > best { 1 } else { tries + 1 };
            best = best.max(came);
            if tries < TRIES && !matches!(trouble, Trouble::Refused) {
                tokio::time::sleep(self.importer.setup.again).await;
                self.check().await?;
                self.connect().await?;
                continue;
            }
            // Is it only this file?
            self.place()?.check().await?;
            self.works().await?;
            return Ok(Err(match trouble {
                Trouble::Refused => "refused",
                _ => "unreadable",
            }));
        }
    }

    fn place(&self) -> Result<&Place, Halt> {
        let place = self.place.as_ref();
        place.ok_or_else(|| anyhow::anyhow!("not connected").into())
    }

    /// Gets a file while its progress is written, and until someone stops the import.
    async fn follow(
        &self,
        path: &str,
        to: &Path,
        limit: u64,
        came: &AtomicU64,
    ) -> Result<Result<Got, Trouble>, Halt> {
        let current = self.import.current.as_ref();
        let before: i64 = current.map_or(0, |c| c.files.iter().map(|f| f.file.size).sum());
        let reserve = self.importer.setup.reserve;
        let mut get = std::pin::pin!(self.place()?.get(path, to, limit, reserve, came));
        loop {
            tokio::select! {
                got = &mut get => return Ok(got),
                _ = tokio::time::sleep(Duration::from_secs(2)) => {
                    self.check().await?;
                    let bytes = before + came.load(Ordering::Relaxed) as i64;
                    sqlx::query("UPDATE imports SET bytes_current = $2 WHERE id = $1")
                        .bind(self.import.id)
                        .bind(bytes)
                        .execute(self.pool())
                        .await?;
                }
            }
        }
    }

    /// The source and the storage answer: what went wrong before is over.
    async fn works(&mut self) -> sqlx::Result<()> {
        if self.is_troubled {
            sqlx::query(
                "UPDATE imports SET problem = NULL, failures = 0, refusals = 0 WHERE id = $1",
            )
            .bind(self.import.id)
            .execute(self.pool())
            .await?;
            (self.import.failures, self.import.refusals) = (0, 0);
            self.is_troubled = false;
        }
        Ok(())
    }

    /// Encrypts a temporary file into storage, and gives its size and SHA-256.
    async fn put(&mut self, path: &Path, key: String) -> Result<(i64, String), Halt> {
        let (store, path) = (self.importer.store.clone(), path.to_path_buf());
        let put = move || {
            let stored = store.store_from(&key, std::fs::File::open(&path)?)?;
            std::fs::remove_file(&path)?;
            Ok(stored)
        };
        let done = work(put).await.map_err(|e| {
            tracing::warn!(error = ?format!("{e:#}"), "an import cannot store a file");
            let full = e.chain().any(|e| {
                let e = e.downcast_ref::<std::io::Error>();
                e.is_some_and(|e| e.kind() == std::io::ErrorKind::StorageFull)
            });
            match full {
                true => Halt::Wait("import_storage_full", 0),
                false => Halt::Wait("import_storage_down", 0),
            }
        })?;
        self.works().await?;
        Ok(done)
    }
}

/// Whether a comic says that it is a manga. One that cannot be read is imported all the same.
async fn is_manga(path: &Path) -> bool {
    let Ok(file) = std::fs::File::open(path) else {
        return false;
    };
    let said = apart::read_json(apart::Task::Manga, Input::File(&file)).await;
    said.unwrap_or(false)
}

async fn work<T: Send + 'static>(
    work: impl FnOnce() -> anyhow::Result<T> + Send + 'static,
) -> anyhow::Result<T> {
    tokio::task::spawn_blocking(work).await?
}

async fn discard(db: &mut PgConnection, key: &str) -> sqlx::Result<()> {
    sqlx::query("INSERT INTO discarded_files (object_key) VALUES ($1) ON CONFLICT DO NOTHING")
        .bind(key)
        .execute(db)
        .await?;
    Ok(())
}

/// Whether the database refuses what a book holds, and always will.
fn is_about_values(e: &sqlx::Error) -> bool {
    let sqlx::Error::Database(e) = e else {
        // A character that text cannot have.
        return matches!(e, sqlx::Error::Encode(_));
    };
    let code = e.code().unwrap_or_default();
    // Values that are wrong, that others forbid, or that are too large for an index.
    ["22", "23", "54"]
        .iter()
        .any(|class| code.starts_with(class))
}
