use std::sync::Arc;

use axum::{
    Router,
    http::{Method, StatusCode},
    routing::get,
};
use axum_test::TestServer;
use nfl_data::{NflData, NflDataConfig, admin_router};
use nfl_model::Season;
use tempfile::TempDir;

async fn nfl(dir: &TempDir) -> Arc<NflData> {
    let config = NflDataConfig::in_dir(dir.path(), Season(2025));
    Arc::new(NflData::connect(config).await.unwrap())
}

async fn app(dir: &TempDir) -> Router {
    Router::new().nest("/nfl-data-admin", admin_router::<()>(nfl(dir).await))
}

#[tokio::test]
async fn landing_page_owns_its_shell_and_urls() {
    let dir = tempfile::tempdir().unwrap();
    let server = TestServer::new(app(&dir).await);
    let response = server.get("/nfl-data-admin").await;
    assert_eq!(response.status_code(), StatusCode::OK);
    let body = response.text();
    assert!(body.contains("<!doctype html>"));
    assert!(body.contains("href=\"/nfl-data-admin/nflverse\""));
    assert!(body.contains("/nfl-data-admin/static/css/admin.css"));
    assert!(body.contains("/nfl-data-admin/static/vendor/js/htmx.min.js"));
    assert!(!body.contains("href=\"/static/"));
    assert!(!body.contains("src=\"/static/"));
    assert!(!body.to_lowercase().contains("league navigation"));
    assert!(!body.contains("alpine"));
    assert!(!body.contains("sse"));
}

#[tokio::test]
async fn router_composes_with_unrelated_host_state() {
    #[derive(Clone)]
    struct HostState;

    let dir = tempfile::tempdir().unwrap();
    let router = Router::<HostState>::new()
        .route("/host", get(|| async { "host" }))
        .merge(admin_router::<HostState>(nfl(&dir).await))
        .with_state(HostState);
    let response = TestServer::new(router).get("/").await;
    assert_eq!(response.status_code(), StatusCode::OK);
}

#[tokio::test]
async fn assets_support_get_head_and_conditional_revalidation() {
    let dir = tempfile::tempdir().unwrap();
    let server = TestServer::new(app(&dir).await);
    for (path, content_type) in [
        ("css/admin.css", "text/css"),
        ("vendor/js/htmx.min.js", "javascript"),
        ("vendor/fonts/geist.woff2", "font/woff2"),
        ("vendor/fonts/geist-mono.woff2", "font/woff2"),
    ] {
        let path = format!("/nfl-data-admin/static/{path}");
        let response = server.get(&path).await;
        assert_eq!(response.status_code(), StatusCode::OK, "{path}");
        let etag = response.header("etag").to_str().unwrap().to_owned();
        let asset = response.as_bytes().to_vec();
        let asset_length = asset.len();
        assert_eq!(
            response
                .header("content-length")
                .to_str()
                .unwrap()
                .parse::<usize>()
                .unwrap(),
            asset_length
        );
        let strong_etag = etag
            .strip_prefix("W/")
            .expect("compressible assets carry a weak etag");
        assert!(strong_etag.starts_with('"') && strong_etag.ends_with('"'));
        assert!(
            response
                .header("content-type")
                .to_str()
                .unwrap()
                .contains(content_type)
        );
        assert_eq!(response.header("cache-control"), "no-cache");

        for tag in [
            etag.clone(),
            strong_etag.to_owned(),
            format!("\"stale\", {etag}"),
            "*".into(),
        ] {
            for method in ["GET", "HEAD"] {
                let conditional = server
                    .method(Method::from_bytes(method.as_bytes()).unwrap(), &path)
                    .add_header("if-none-match", tag.clone())
                    .await;
                assert_eq!(conditional.header("etag"), etag);
                assert_eq!(conditional.header("vary"), "accept-encoding");
                assert_eq!(conditional.header("cache-control"), "no-cache");
                assert!(conditional.as_bytes().is_empty());
            }
        }
        for method in ["GET", "HEAD"] {
            for matching_tag in [etag.clone(), strong_etag.to_owned()] {
                let conditional = server
                    .method(Method::from_bytes(method.as_bytes()).unwrap(), &path)
                    .add_header("if-none-match", "\"stale\"")
                    .add_header("if-none-match", matching_tag)
                    .await;
                assert_eq!(conditional.status_code(), StatusCode::NOT_MODIFIED);
                assert_eq!(conditional.header("etag"), etag);
                assert_eq!(conditional.header("cache-control"), "no-cache");
                assert!(conditional.as_bytes().is_empty());
            }
        }
        let stale_get = server
            .get(&path)
            .add_header("if-none-match", "\"stale\"")
            .add_header("if-none-match", "\"also-stale\"")
            .await;
        assert_eq!(stale_get.status_code(), StatusCode::OK);
        assert_eq!(stale_get.as_bytes().as_ref(), asset.as_slice());
        let stale_head = server
            .method(Method::HEAD, &path)
            .add_header("if-none-match", "\"stale\"")
            .add_header("if-none-match", "\"also-stale\"")
            .await;
        assert_eq!(stale_head.status_code(), StatusCode::OK);
        assert!(stale_head.as_bytes().is_empty());
        assert_eq!(
            stale_head
                .header("content-length")
                .to_str()
                .unwrap()
                .parse::<usize>()
                .unwrap(),
            asset_length
        );
        let head = server.method(Method::HEAD, &path).await;
        assert_eq!(head.status_code(), StatusCode::OK);
        assert!(head.as_bytes().is_empty());
        assert_eq!(
            head.header("content-length")
                .to_str()
                .unwrap()
                .parse::<usize>()
                .unwrap(),
            asset_length
        );
    }
}

#[tokio::test]
async fn unknown_and_traversal_asset_paths_are_not_served() {
    let dir = tempfile::tempdir().unwrap();
    let server = TestServer::new(app(&dir).await);
    for path in [
        "/nfl-data-admin/static/missing.js",
        "/nfl-data-admin/static/../Cargo.toml",
        "/nfl-data-admin/static/%2e%2e/Cargo.toml",
    ] {
        assert_ne!(
            server.get(path).await.status_code(),
            StatusCode::OK,
            "{path}"
        );
    }
}

#[tokio::test]
async fn stylesheet_and_fonts_use_only_the_admin_namespace() {
    let dir = tempfile::tempdir().unwrap();
    let server = TestServer::new(app(&dir).await);
    let css = server.get("/nfl-data-admin/static/css/admin.css").await;
    assert_eq!(css.status_code(), StatusCode::OK);
    let body = css.text();
    for font in ["geist.woff2", "geist-mono.woff2"] {
        let url = format!("/nfl-data-admin/static/vendor/fonts/{font}");
        assert!(body.contains(&url));
        assert_eq!(server.get(&url).await.status_code(), StatusCode::OK);
    }
}
