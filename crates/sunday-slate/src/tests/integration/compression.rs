use axum::http::{StatusCode, header};
use axum_test::TestResponse;

use crate::tests::TestApp;

async fn get_accepting(app: &TestApp, path: &str, encoding: &str) -> TestResponse {
    app.server
        .get(path)
        .add_header(header::ACCEPT_ENCODING, encoding)
        .await
}

#[tokio::test]
async fn html_is_compressed_with_the_negotiated_encoding() {
    let mut app = TestApp::new().await;
    app.login_admin().await;
    app.clear_cookies();

    let plain = app.get("/login").await;
    plain.assert_status_ok();
    assert!(plain.maybe_header(header::CONTENT_ENCODING).is_none());

    let compressed = get_accepting(&app, "/login", "gzip, br").await;
    compressed.assert_status_ok();
    assert_eq!(compressed.header(header::CONTENT_ENCODING), "br");
    assert_eq!(compressed.header(header::VARY), "accept-encoding");
}

#[tokio::test]
async fn compressed_css_revalidates_by_etag() {
    let app = TestApp::new().await;
    let path = "/static/vendor/phosphor/regular.css";

    let css = get_accepting(&app, path, "gzip").await;
    css.assert_status_ok();
    assert_eq!(css.header(header::CONTENT_ENCODING), "gzip");
    let etag = css.header(header::ETAG);
    assert!(etag.to_str().unwrap().starts_with("W/"));

    let cached = app
        .server
        .get(path)
        .add_header(header::ACCEPT_ENCODING, "gzip")
        .add_header(header::IF_NONE_MATCH, etag)
        .await;
    cached.assert_status(StatusCode::NOT_MODIFIED);
    assert_eq!(cached.header(header::VARY), css.header(header::VARY));
}

#[tokio::test]
async fn fonts_images_and_tiny_bodies_are_not_compressed() {
    let app = TestApp::new().await;
    for path in [
        "/static/vendor/fonts/geist.woff2",
        "/static/img/app-icon-192.png",
        "/static/manifest.webmanifest",
    ] {
        let response = get_accepting(&app, path, "gzip, br").await;
        response.assert_status_ok();
        assert!(
            response.maybe_header(header::CONTENT_ENCODING).is_none(),
            "{path}"
        );
    }
}
