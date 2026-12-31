use std::sync::Arc;
use std::time::Duration;

use nfl_data::{NflData, NflDataConfig};
use nfl_fakes::FakeNflverse;
use nfl_model::{Game, Player, Season, SeasonWeek, TeamAbbr, Week, WeeklyRosterEntry};

fn player() -> Player {
    Player {
        gsis_id: "00-P".into(),
        espn_id: Some("42".into()),
        full_name: "Player Table".into(),
        first_name: None,
        last_name: None,
        position: Some("RB".into()),
        latest_team: Some(TeamAbbr::KC),
        headshot_url: Some("https://example.test/player.png".into()),
    }
}

#[tokio::test]
async fn empty_nflverse_reads_preserve_missing_result_behavior() {
    let dir = tempfile::tempdir().unwrap();
    let nfl = NflData::connect(NflDataConfig::in_dir(dir.path(), Season(2025)))
        .await
        .unwrap();
    assert!(nfl.players().await.unwrap().is_empty());
    assert!(
        nfl.identify(&[nfl_model::NflPlayerId("missing".into())])
            .await
            .unwrap()
            .is_empty()
    );
    let team = TeamAbbr::KC;
    let week = SeasonWeek::new(Season(2025), Week(1)).unwrap();
    assert!(nfl.weekly_roster(week, &team).await.unwrap().is_empty());
    assert!(nfl.player_week_stats(week).await.unwrap().is_empty());
    assert!(nfl.team_week_stats(week).await.unwrap().is_empty());
}

#[tokio::test]
async fn imported_records_preserve_identity_and_prefer_players() {
    let season = Season(2025);
    let week_1 = SeasonWeek::new(season, Week(1)).unwrap();
    let roster = |id: &str| WeeklyRosterEntry {
        season_week: week_1,
        team: TeamAbbr::BUF,
        gsis_id: Some(id.into()),
        espn_id: None,
        sleeper_id: None,
        rotowire_id: None,
        full_name: "Roster Name".into(),
        last_name: None,
        position: Some("WR".into()),
    };
    let nflverse = FakeNflverse::start(season).await;
    nflverse.publish(
        &[player()],
        &[Game {
            game_id: "2025_01_BUF_KC".into(),
            season_week: week_1,
            kickoff: None,
            home_team: TeamAbbr::KC,
            away_team: TeamAbbr::BUF,
            home_score: None,
            away_score: None,
        }],
    );
    nflverse.publish_rosters(&[roster("00-P"), roster("00-R")]);
    let dir = tempfile::tempdir().unwrap();
    let nfl = Arc::new(
        NflData::connect(NflDataConfig {
            github_api_base: nflverse.uri(),
            refresh_interval: Some(Duration::from_secs(3600)),
            ..NflDataConfig::in_dir(dir.path(), season)
        })
        .await
        .unwrap(),
    );
    nfl.start_background_tasks();
    // Rosters are imported after the players.
    tokio::time::timeout(Duration::from_secs(10), async {
        while nfl
            .weekly_roster(week_1, &TeamAbbr::BUF)
            .await
            .unwrap()
            .is_empty()
        {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the first sync imports the rosters");
    assert_eq!(nfl.players().await.unwrap(), [player()]);
    assert_eq!(
        nfl.weekly_roster(week_1, &TeamAbbr::BUF)
            .await
            .unwrap()
            .len(),
        2
    );
    let identities = nfl
        .identify(&[
            nfl_model::NflPlayerId("00-P".into()),
            nfl_model::NflPlayerId("00-R".into()),
            nfl_model::NflPlayerId("missing".into()),
        ])
        .await
        .unwrap();
    assert_eq!(identities.len(), 2);
    assert_eq!(
        identities[&nfl_model::NflPlayerId("00-P".into())].name,
        "Player Table"
    );
    assert_eq!(
        identities[&nfl_model::NflPlayerId("00-P".into())].headshot_url,
        player().headshot_url
    );
    assert_eq!(
        identities[&nfl_model::NflPlayerId("00-R".into())].name,
        "Roster Name"
    );
    assert_eq!(
        identities[&nfl_model::NflPlayerId("00-R".into())].team,
        Some(TeamAbbr::BUF)
    );
    assert!(
        identities[&nfl_model::NflPlayerId("00-R".into())]
            .headshot_url
            .is_none()
    );
}
