//! Confines Calibre imports and exports by server path to one folder.
//!
//! Any user can create a library and therefore call these operations, so a path
//! received from a request must never reach the rest of the file system. The
//! folder is chosen by the server's operator; without it, server paths are off.

use std::path::{Path, PathBuf};

use anyhow::{bail, ensure, Context, Result};

/// The only folder that server-path imports and exports may use.
#[derive(Clone, Debug)]
pub struct CalibreDir {
    /// Canonical, so that containment checks cannot be fooled by symbolic links.
    root: PathBuf,
}

impl CalibreDir {
    pub fn new(dir: &Path) -> Result<Self> {
        let root = dir
            .canonicalize()
            .with_context(|| format!("cannot open {}", dir.display()))?;
        ensure!(root.is_dir(), "{} is not a folder", root.display());
        Ok(Self { root })
    }

    pub fn path(&self) -> &Path {
        &self.root
    }

    /// Resolves an existing folder, given relative to the root or as an absolute path.
    pub fn existing(&self, requested: &str) -> Result<PathBuf> {
        self.contained(&self.root.join(requested))
    }

    /// Creates a new folder. An existing one is refused, so that an export can
    /// never overwrite a library that is already there.
    pub fn create(&self, requested: &str) -> Result<PathBuf> {
        let target = self.root.join(requested);
        let (Some(parent), Some(name)) = (target.parent(), target.file_name()) else {
            bail!("invalid folder name");
        };
        let folder = self.contained(parent)?.join(name);
        std::fs::create_dir(&folder).map_err(|e| match e.kind() {
            std::io::ErrorKind::AlreadyExists => anyhow::anyhow!("this folder already exists"),
            _ => anyhow::anyhow!("cannot create this folder"),
        })?;
        Ok(folder)
    }

    /// Missing and forbidden paths give the same error: a distinct one would let
    /// callers find out which files exist on the server.
    fn contained(&self, path: &Path) -> Result<PathBuf> {
        match path.canonicalize() {
            Ok(p) if p.starts_with(&self.root) => Ok(p),
            _ => bail!("folder not found in the Calibre folder of the server"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `<tmp>/allowed/library` is reachable, `<tmp>/secret` is not.
    struct Fixture {
        tmp: PathBuf,
        dir: CalibreDir,
    }

    impl Fixture {
        fn new() -> Self {
            let tmp =
                std::env::temp_dir().join(format!("rayonne-calibre-dir-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(tmp.join("allowed/library")).unwrap();
            std::fs::create_dir_all(tmp.join("allowed-too")).unwrap();
            std::fs::create_dir_all(tmp.join("secret")).unwrap();
            let dir = CalibreDir::new(&tmp.join("allowed")).unwrap();
            Self { tmp, dir }
        }

        fn absolute(&self, rel: &str) -> String {
            self.tmp.join(rel).to_str().unwrap().to_string()
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.tmp);
        }
    }

    #[test]
    fn accepts_folders_inside_the_root() {
        let f = Fixture::new();
        let library = f.dir.path().join("library");
        assert_eq!(f.dir.existing("library").unwrap(), library);
        assert_eq!(
            f.dir.existing(&f.absolute("allowed/library")).unwrap(),
            library
        );
        assert_eq!(f.dir.existing("").unwrap(), f.dir.path());

        let export = f.dir.create("library/export").unwrap();
        assert_eq!(export, library.join("export"));
        assert!(export.is_dir());
    }

    #[test]
    fn rejects_paths_leaving_the_root() {
        let f = Fixture::new();
        for path in [
            "..".to_string(),
            "../secret".to_string(),
            "library/../../secret".to_string(),
            "/etc".to_string(),
            f.absolute("secret"),
            // Shares the root's name as a prefix, without being inside it.
            f.absolute("allowed-too"),
        ] {
            assert!(f.dir.existing(&path).is_err(), "import accepted: {path}");
            let target = format!("{path}/new");
            assert!(f.dir.create(&target).is_err(), "export accepted: {target}");
        }
        assert!(f.dir.create("..").is_err());
        assert!(f.dir.create("../new").is_err());
        assert!(!f.tmp.join("new").exists());
        assert!(!f.tmp.join("secret/new").exists());
    }

    #[test]
    fn does_not_reveal_whether_a_forbidden_path_exists() {
        let f = Fixture::new();
        let error = |path: &str| f.dir.existing(path).unwrap_err().to_string();
        assert_eq!(error("../secret"), error("../missing"));
    }

    #[test]
    fn never_reuses_an_existing_folder() {
        let f = Fixture::new();
        assert!(f.dir.create("library").is_err());
        assert!(f.dir.create("").is_err());
    }

    #[cfg(unix)]
    #[test]
    fn rejects_symbolic_links_leaving_the_root() {
        let f = Fixture::new();
        std::os::unix::fs::symlink(f.tmp.join("secret"), f.dir.path().join("link")).unwrap();
        assert!(f.dir.existing("link").is_err());
        assert!(f.dir.create("link/new").is_err());
        assert!(f.dir.create("link").is_err());
    }
}
