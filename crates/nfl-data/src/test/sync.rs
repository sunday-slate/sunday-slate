use crate::test::test_support::{TestNfl, mock_nfl_with_schedule};
use nflverse_data::Dataset;
use wiremock::{
    Mock, MockServer, ResponseTemplate,
    matchers::{method, path},
};

#[tokio::test]
async fn a_sync_changes_the_stored_freshness() {
    let (nfl, _server) = mock_nfl_with_schedule(true).await;
    let before = nfl.nflverse.freshness().await.unwrap();
    assert!(
        nfl.nflverse
            .sync()
            .await
            .unwrap()
            .datasets
            .iter()
            .any(|row| {
                row.dataset == Dataset::Schedules
                    && matches!(row.status, nflverse_data::DatasetStatus::Updated { .. })
            })
    );
    assert_ne!(before, nfl.nflverse.freshness().await.unwrap());
}

#[tokio::test]
async fn internal_sync_keeps_upstream_configuration_and_partial_failure_coverage() {
    let server = MockServer::start().await;
    for tag in [
        "schedules",
        "players",
        "weekly_rosters",
        "stats_player",
        "pbp",
        "snap_counts",
    ] {
        let response = if tag == "schedules" {
            ResponseTemplate::new(200).set_body_string(format!(
                r#"{{"assets":[{{"name":"games.csv","browser_download_url":"{}/games.csv","updated_at":"2026-01-01T00:00:00Z"}}]}}"#,
                server.uri()
            ))
        } else {
            ResponseTemplate::new(503)
        };
        Mock::given(method("GET"))
            .and(path(format!(
                "/repos/nflverse/nflverse-data/releases/tags/{tag}"
            )))
            .respond_with(response)
            .mount(&server)
            .await;
    }
    Mock::given(method("GET"))
        .and(path("/games.csv"))
        .respond_with(ResponseTemplate::new(200).set_body_string(
            "game_id,season,week,game_type,gameday,gametime,home_team,away_team,home_score,away_score\n2025_01_BUF_KC,2025,1,REG,2025-09-07,13:00,KC,BUF,,\n2024_01_BUF_KC,2024,1,REG,2024-09-08,13:00,KC,BUF,,\n",
        ))
        .mount(&server)
        .await;
    let nfl = TestNfl::new_with(nfl_model::Season(2025), |config| {
        config.github_api_base = server.uri();
    })
    .await;
    let report = nfl.nflverse.sync().await.unwrap();
    assert!(!report.all_ok());
    assert!(matches!(
        report.datasets[0].status,
        nflverse_data::DatasetStatus::Updated { assets: 1, rows: 1 }
    ));
    assert!(
        report.datasets[1..]
            .iter()
            .all(|row| matches!(row.status, nflverse_data::DatasetStatus::Failed(_)))
    );
    assert_eq!(
        crate::nflverse::games(&nfl.nflverse, nfl_model::Season(2025))
            .await
            .unwrap()
            .len(),
        1
    );
    assert!(
        crate::nflverse::games(&nfl.nflverse, nfl_model::Season(2024))
            .await
            .unwrap()
            .is_empty()
    );
}
