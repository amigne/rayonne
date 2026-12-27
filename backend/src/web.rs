use std::path::PathBuf;

use axum::http::{header, HeaderName, HeaderValue};
use axum::Router;
use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use sha2::{Digest, Sha256};
use tower_http::services::{ServeDir, ServeFile};
use tower_http::set_header::SetResponseHeaderLayer;

/// Where the captcha comes from, when there is one.
const CAPTCHA: &str = "https://challenges.cloudflare.com";

/// Folders of files that the interface loads. No address of its own is below them.
const FILES: [&str; 2] = ["assets", "pdfjs"];

fn static_dir() -> PathBuf {
    let dir = std::env::var_os("RAYONNE_STATIC_DIR");
    dir.map_or_else(|| "frontend/dist".into(), PathBuf::from)
}

/// Serves the files of the web interface.
///
/// Serves the content of `RAYONNE_STATIC_DIR` (`frontend/dist` by default), and
/// `index.html` for the addresses that the interface handles itself. A page opened before
/// an update asks for files that are gone: `index.html` instead would hide it.
pub fn static_service() -> Router {
    serve(static_dir())
}

fn serve(dir: PathBuf) -> Router {
    let index = ServeFile::new(dir.join("index.html"));
    FILES
        .iter()
        .fold(Router::new(), |router, folder| {
            router.nest_service(&format!("/{folder}"), ServeDir::new(dir.join(folder)))
        })
        .fallback_service(ServeDir::new(dir).fallback(index))
}

/// Tells browsers what the pages may do. HTTPS is up to the proxy, and so is
/// `Strict-Transport-Security`.
pub fn protect(router: Router) -> Router {
    let page = std::fs::read_to_string(static_dir().join("index.html")).unwrap_or_default();
    let policy = HeaderValue::from_str(&policy(&page)).expect("only ASCII");
    let set = |name: HeaderName, value| SetResponseHeaderLayer::overriding(name, value);
    router
        // The description of the API has its own.
        .layer(SetResponseHeaderLayer::if_not_present(
            header::CONTENT_SECURITY_POLICY,
            policy,
        ))
        .layer(set(
            header::X_CONTENT_TYPE_OPTIONS,
            HeaderValue::from_static("nosniff"),
        ))
        .layer(set(
            header::X_FRAME_OPTIONS,
            HeaderValue::from_static("DENY"),
        ))
        .layer(set(
            header::REFERRER_POLICY,
            HeaderValue::from_static("no-referrer"),
        ))
}

fn policy(page: &str) -> String {
    let scripts = script_hashes(page);
    [
        "default-src 'none'".to_string(),
        // The PDF reader has decoders in WebAssembly.
        format!("script-src 'self' 'wasm-unsafe-eval' {CAPTCHA}{scripts}"),
        "worker-src 'self' blob:".to_string(),
        // Books have their own styles, and so do elements of the interface.
        "style-src 'self' 'unsafe-inline' blob:".to_string(),
        "img-src 'self' blob: data:".to_string(),
        "font-src 'self' blob: data:".to_string(),
        "media-src 'self' blob:".to_string(),
        "connect-src 'self' blob:".to_string(),
        format!("frame-src 'self' blob: {CAPTCHA}"),
        "form-action 'self'".to_string(),
        // The reader of EPUBs sets that of each chapter.
        "base-uri 'self'".to_string(),
        "frame-ancestors 'none'".to_string(),
    ]
    .join("; ")
}

/// What allows the scripts written in a page, and no others.
pub fn script_hashes(page: &str) -> String {
    inline_scripts(page)
        .map(|script| format!(" 'sha256-{}'", BASE64.encode(Sha256::digest(script))))
        .collect()
}

/// Scripts written in a page itself, which the build leaves as they are.
fn inline_scripts(page: &str) -> impl Iterator<Item = &str> {
    page.split("<script>")
        .skip(1)
        .filter_map(|rest| rest.split_once("</script>").map(|(script, _)| script))
}

#[cfg(test)]
mod tests {
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use http_body_util::BodyExt;
    use sqlx::PgPool;
    use tower::ServiceExt;

    use super::*;
    use crate::test_support::TestApp;

    #[test]
    fn only_the_scripts_of_the_page_are_allowed() {
        let page = "<script>\n a()\n</script><script type=\"module\" src=\"/a.js\"></script>";
        let scripts: Vec<_> = inline_scripts(page).collect();
        assert_eq!(scripts, ["\n a()\n"]);
        let policy = policy("<script>alert('x')</script>");
        // From `printf "alert('x')" | openssl dgst -sha256 -binary | base64`.
        assert!(
            policy.contains(" 'sha256-JPoFjrDvGjII2ZQr0zVCLdwImped9XUzr7nzeL7Ser0='"),
            "{policy}"
        );
        let scripts = policy.split("; ").find(|p| p.starts_with("script-src"));
        assert!(!scripts.unwrap().contains("unsafe-inline"));
        assert_eq!(
            inline_scripts(include_str!("../../frontend/index.html")).count(),
            1
        );
    }

    #[tokio::test]
    async fn a_file_that_is_gone_is_not_the_interface() {
        let dir = std::env::temp_dir().join(format!("rayonne-site-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(dir.join("assets")).unwrap();
        std::fs::write(dir.join("index.html"), "the interface").unwrap();
        std::fs::write(dir.join("assets/new.js"), "a script").unwrap();
        let site = serve(dir.clone());
        for (path, status, content) in [
            ("/", StatusCode::OK, "the interface"),
            ("/some/address?book=1", StatusCode::OK, "the interface"),
            ("/assets/new.js", StatusCode::OK, "a script"),
            ("/assets/old.js", StatusCode::NOT_FOUND, ""),
            ("/pdfjs/wasm/old.wasm", StatusCode::NOT_FOUND, ""),
        ] {
            let request = Request::get(path).body(Body::empty()).unwrap();
            let answer = site.clone().oneshot(request).await.unwrap();
            assert_eq!(answer.status(), status, "{path}");
            let body = answer.into_body().collect().await.unwrap().to_bytes();
            assert_eq!(body, content, "{path}");
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[sqlx::test]
    async fn the_interface_and_the_api_have_the_headers(pool: PgPool) {
        let app = TestApp::new(pool);
        for path in ["/", "/api/health", "/api/nothing", "/api/me"] {
            let headers = app.headers(path).await;
            for (name, value) in [
                ("x-content-type-options", "nosniff"),
                ("x-frame-options", "DENY"),
                ("referrer-policy", "no-referrer"),
            ] {
                assert_eq!(headers[name], value, "{path}");
            }
            let policy = headers["content-security-policy"].to_str().unwrap();
            assert!(policy.contains("frame-ancestors 'none'"), "{path}");
        }
        // It runs a program of another site, which must not reach the session.
        let docs = app.headers("/api/docs").await;
        let policy = docs["content-security-policy"].to_str().unwrap();
        assert!(policy.starts_with("sandbox allow-scripts allow-popups;"));
        assert!(!policy.contains("allow-same-origin"));
    }
}
