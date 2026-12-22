use crate::health;
use crate::tests::TestApp;
use axum::response::Redirect;
use axum::routing::get;

#[tokio::test]
async fn healthz_answers_an_anonymous_fresh_install_without_a_session() {
    let app = TestApp::new().await;

    let resp = app.get("/healthz").await;

    resp.assert_status_ok();
    assert_eq!(resp.text(), "ok");
    assert_eq!(
        resp.maybe_header("location")
            .map(|v| v.to_str().unwrap().to_string()),
        None,
        "the health probe must not redirect to /setup on a fresh install"
    );
    assert!(
        resp.maybe_header("set-cookie").is_none(),
        "the health probe must not create a session"
    );
}

async fn serve(bind_addr: &str, router: axum::Router) -> std::net::SocketAddr {
    let listener = tokio::net::TcpListener::bind(bind_addr).await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    addr
}

#[tokio::test]
async fn probe_reaches_a_server_bound_to_all_interfaces_through_loopback() {
    let router = axum::Router::new().route("/healthz", get(|| async { "ok" }));
    let addr = serve("0.0.0.0:0", router).await;

    health::probe(&format!("0.0.0.0:{}", addr.port()))
        .await
        .expect("probe should pass against a healthy server");
}

#[tokio::test]
async fn probe_fails_when_healthz_redirects_even_to_a_page_that_answers_200() {
    let router = axum::Router::new()
        .route(
            "/healthz",
            get(|| async { Redirect::temporary("/elsewhere") }),
        )
        .route("/elsewhere", get(|| async { "ok" }));
    let addr = serve("127.0.0.1:0", router).await;

    let error = health::probe(&addr.to_string())
        .await
        .expect_err("probe should not follow the redirect");
    assert!(error.to_string().contains("307"), "{error:#}");
}
