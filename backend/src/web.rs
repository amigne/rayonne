use tower_http::services::{ServeDir, ServeFile};

/// Serves the files of the web interface.
///
/// Serves the content of `RAYONNE_STATIC_DIR` (`frontend/dist` by default), and
/// `index.html` for the addresses that the interface handles itself.
pub fn static_service() -> ServeDir<ServeFile> {
    let static_dir =
        std::env::var("RAYONNE_STATIC_DIR").unwrap_or_else(|_| "frontend/dist".to_string());
    let index = format!("{static_dir}/index.html");
    ServeDir::new(static_dir).fallback(ServeFile::new(index))
}
