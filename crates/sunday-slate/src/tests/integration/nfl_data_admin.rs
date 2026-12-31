use crate::tests::TestApp;
use crate::tests::factories::{self, UserOptions};
use axum::http::StatusCode;

#[tokio::test]
async fn admin_follows_tools_to_nflverse_without_a_league_or_team() {
    let app = TestApp::new().await;
    let admin = factories::user(
        &app.pool,
        UserOptions {
            is_admin: true,
            ..Default::default()
        },
    )
    .await;
    app.login_as(&admin.user).await;

    let tools = app.get("/admin").await;
    tools.assert_status_ok();
    assert!(tools.text().contains("NFL Data Admin"));
    assert!(!tools.text().contains("/admin/nfl-sync"));

    let landing = app.get("/nfl-data-admin").await;
    landing.assert_status_ok();
    assert!(landing.text().contains("/nfl-data-admin/nflverse"));
    assert!(landing.text().contains("/admin"));

    let nflverse = app.get("/nfl-data-admin/nflverse").await;
    nflverse.assert_status_ok();
    assert!(nflverse.text().contains("schedules"));
    assert!(nflverse.text().contains("/nfl-data-admin"));

    let panel = app.post_htmx("/nfl-data-admin/nflverse", "").await;
    panel.assert_status_ok();
    assert!(panel.text().contains("id=\"nfl-sync-panel\""));
    tokio::time::timeout(std::time::Duration::from_secs(2), async {
        while app.nflverse.request_count().await == 0 {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("authorized manual refresh reaches nflverse");
}

#[tokio::test]
async fn anonymous_and_non_admin_cannot_read_or_sync_nfl_data() {
    let app = TestApp::new().await;
    for path in [
        "/nfl-data-admin",
        "/nfl-data-admin/nflverse",
        "/nfl-data-admin/static/css/admin.css",
    ] {
        let anonymous = app.get(path).await;
        assert!(anonymous.status_code().is_redirection(), "{path}");
        assert!(
            anonymous
                .header("location")
                .to_str()
                .unwrap()
                .starts_with("/login")
        );
    }
    let anonymous_post = app.post("/nfl-data-admin/nflverse", "").await;
    assert!(anonymous_post.status_code().is_redirection());
    assert!(
        anonymous_post
            .header("location")
            .to_str()
            .unwrap()
            .starts_with("/login")
    );
    let user = factories::user(&app.pool, UserOptions::default()).await;
    app.login_as(&user.user).await;
    for path in [
        "/nfl-data-admin",
        "/nfl-data-admin/nflverse",
        "/nfl-data-admin/static/css/admin.css",
    ] {
        app.get(path).await.assert_status(StatusCode::FORBIDDEN);
    }
    app.post("/nfl-data-admin/nflverse", "")
        .await
        .assert_status(StatusCode::FORBIDDEN);
    assert_eq!(app.nflverse.request_count().await, 0);
}

#[tokio::test]
async fn non_admin_cannot_import_salaries_or_link_players() {
    let app = TestApp::new().await;
    let user = factories::user(&app.pool, UserOptions::default()).await;
    app.login_as(&user.user).await;
    for path in [
        "/nfl-data-admin/salary-imports",
        "/nfl-data-admin/salary-imports/2026001/players/1/resolve",
    ] {
        app.post(path, "")
            .await
            .assert_status(StatusCode::FORBIDDEN);
    }
}

#[test]
fn nfl_admin_prefix_matching_is_boundary_aware() {
    use crate::admin::is_admin_path;

    for path in [
        "/admin",
        "/admin/",
        "/admin/tools",
        "/nfl-data-admin",
        "/nfl-data-admin/nflverse",
    ] {
        assert!(is_admin_path(path), "{path}");
    }
    for path in ["/administrator", "/admin-extra", "/nfl-data-admin-extra"] {
        assert!(!is_admin_path(path), "{path}");
    }
}
