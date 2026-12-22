use tower_http::services::{ServeDir, ServeFile};

/// Service de fichiers statiques pour l'interface web (SPA Svelte).
///
/// Sert le contenu de `RAYONNE_STATIC_DIR` (défaut `frontend/dist`) et
/// retombe sur `index.html` pour les routes gérées côté client.
pub fn static_service() -> ServeDir<ServeFile> {
    let static_dir =
        std::env::var("RAYONNE_STATIC_DIR").unwrap_or_else(|_| "frontend/dist".to_string());
    let index = format!("{static_dir}/index.html");
    ServeDir::new(static_dir).fallback(ServeFile::new(index))
}
