#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::Duration;

    use axum::http::StatusCode;

    use crate::NflData;
    use crate::scoring::score_player;
    use crate::slates::SlateId;
    use crate::store::player_link::{self, PlayerLink};
    use crate::test::factories;
    use crate::test::test_support::{
        MockAsset, NflverseMock, TestNfl, espn_config, execute, mock_nfl, mock_nfl_delayed,
        poll_until, sleeper_config,
    };
    use crate::web::tests::salary_fixture::{admin_server, salary_upload_form};
    use nfl_fakes::{FakeEspn, FakeSleeper, Projections};
    use nfl_model::{NflPlayerId, Player, PlayerWeekStats, Season, SeasonWeek, TeamAbbr, Week};
    use time::OffsetDateTime;
    use time::macros::datetime;
    use utils::background::{LastRun, RunnerState};

    async fn wait_for_requests(server: &wiremock::MockServer, expected: usize) {
        tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                if server.received_requests().await.unwrap().len() >= expected {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("expected requests");
    }

    #[tokio::test]
    async fn construction_and_disabled_lifecycle_make_no_requests() {
        for interval in [None, Some(Duration::ZERO)] {
            let (nfl, server) = mock_nfl(interval).await;
            nfl.start_background_tasks();
            nfl.start_background_tasks();
            nfl.stop_background_tasks();
            nfl.stop_background_tasks();
            tokio::time::sleep(Duration::from_millis(50)).await;
            assert!(server.received_requests().await.unwrap().is_empty());
        }
    }

    #[tokio::test]
    async fn stopping_services_does_not_cancel_running_refresh() {
        let (nfl, _server) = mock_nfl_delayed(Duration::from_millis(200)).await;
        assert!(nfl.nflverse.request_refresh().await.unwrap());
        tokio::time::timeout(Duration::from_secs(1), async {
            while !matches!(nfl.nflverse.refresh_status(), RunnerState::Running { .. }) {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        nfl.stop_background_tasks();
        tokio::time::sleep(Duration::from_millis(30)).await;
        assert!(matches!(
            nfl.nflverse.refresh_status(),
            RunnerState::Running { .. }
        ));
        tokio::time::timeout(Duration::from_secs(3), async {
            while matches!(nfl.nflverse.refresh_status(), RunnerState::Running { .. }) {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        assert!(matches!(
            nfl.nflverse.refresh_status(),
            RunnerState::Idle { last: Some(_) }
        ));
    }

    #[tokio::test]
    async fn lifecycle_syncs_an_empty_cache_at_once_without_duplicate_timers() {
        let (nfl, server) = mock_nfl(Some(Duration::from_secs(3600))).await;
        nfl.start_background_tasks();
        nfl.start_background_tasks();
        wait_for_requests(&server, 6).await;
        tokio::time::sleep(Duration::from_millis(60)).await;
        assert_eq!(server.received_requests().await.unwrap().len(), 6);
        nfl.stop_background_tasks();
    }

    #[tokio::test]
    async fn lifecycle_restart_waits_out_the_interval_since_the_last_sync() {
        let nfl = TestNfl::new_with(Season(2025), |config| {
            config.refresh_interval = Some(Duration::from_secs(3600));
        })
        .await;
        nfl.import(&[], &[factories::game_at("2025_01_BUF_KC", 1, KICKOFF)])
            .await;
        let synced = nfl.upstream.request_count().await;

        // Restarting right after a sync makes no requests until the interval is up.
        nfl.start_background_tasks();
        nfl.stop_background_tasks();
        nfl.start_background_tasks();
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(nfl.upstream.request_count().await, synced);
        nfl.stop_background_tasks();

        // Restarting after the interval has passed syncs at once.
        let nflverse = sqlx::SqlitePool::connect(&nfl.config.nflverse_database_url)
            .await
            .unwrap();
        sqlx::query("UPDATE sync_check SET checked_at = datetime('now', '-2 hours')")
            .execute(&nflverse)
            .await
            .unwrap();
        nfl.start_background_tasks();
        poll_until("the restart syncs", async || {
            nfl.upstream.request_count().await > synced
        })
        .await;
    }

    fn worker_abort_handle(nfl: &NflData) -> tokio::task::AbortHandle {
        nfl.update_worker
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .as_ref()
            .expect("the worker is spawned")
            .abort_handle()
    }

    #[tokio::test]
    async fn start_is_idempotent_and_stop_keeps_the_worker() {
        let (nfl, _server) = mock_nfl(None).await;
        nfl.start_background_tasks();
        let abort = worker_abort_handle(&nfl);

        // A repeated start is a no-op: the same worker keeps running.
        nfl.start_background_tasks();
        assert!(
            !abort.is_finished(),
            "the first start's worker is still running"
        );

        // Stopping the scheduler leaves the notification task alone.
        nfl.stop_background_tasks();
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(!abort.is_finished(), "the scheduler stop keeps the worker");
    }

    #[tokio::test]
    async fn dropping_the_handle_aborts_the_worker() {
        let (nfl, _server) = mock_nfl(None).await;
        nfl.start_background_tasks();
        let abort = worker_abort_handle(&nfl);

        // The task holds no strong handle, so the last Arc owner can go.
        drop(nfl);
        tokio::time::timeout(Duration::from_secs(3), async {
            while !abort.is_finished() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("the notification task is aborted with its handle");
    }

    // ---- the sync notification ----

    const WEEK_NUM: u8 = 14;
    /// 13:00 Eastern on the fixture's Sunday: inside the main slate window.
    const KICKOFF: OffsetDateTime = datetime!(2030-01-06 18:00 UTC);
    /// Release `updated_at` stamps the fixtures advance between syncs.
    const RELEASE_AT_1: &str = "2026-03-01T00:00:00Z";
    const RELEASE_AT_2: &str = "2026-03-02T00:00:00Z";

    const SALARIES_CSV: &str = "\
Id,Position,First Name,Nickname,Last Name,FPPG,Played,Salary,Game,Team,Opponent,Injury Indicator,Injury Details,Tier,,,Roster Position
9001-1,RB,Mack,Mack Runner,Runner,,0,9000,KC@BUF,KC,BUF,,,,,,RB/FLEX
";

    fn salaried_week() -> SeasonWeek {
        SeasonWeek {
            season: Season(2026),
            week: Week(WEEK_NUM),
        }
    }

    fn salaried_slate_id() -> SlateId {
        SlateId(i64::from(salaried_week().encode()) * 10 + 1)
    }

    fn mack_id() -> NflPlayerId {
        NflPlayerId("00-MACK".into())
    }

    fn mack_stats(rushing_yards: i32) -> PlayerWeekStats {
        PlayerWeekStats {
            season_week: SeasonWeek::new(Season(2026), Week(WEEK_NUM - 1)).unwrap(),
            gsis_id: "00-MACK".into(),
            team: TeamAbbr::KC,
            opponent: Some(TeamAbbr::BUF),
            completions: 0,
            attempts: 0,
            passing_yards: 0,
            passing_tds: 0,
            passing_interceptions: 0,
            rushing_attempts: 1,
            rushing_yards,
            rushing_tds: 1,
            targets: 0,
            receptions: 0,
            receiving_yards: 0,
            receiving_tds: 0,
            fumbles_lost: 0,
            two_point_conversions: 0,
            special_teams_tds: 0,
            fumble_recovery_tds: 0,
        }
    }

    /// The salaried week's rows and Mack's link.
    async fn save_salaries(nfl: &NflData) {
        let rows = crate::salaries::parse_fanduel_csv(
            &nfl.fanduel,
            salaried_week(),
            SALARIES_CSV.as_bytes(),
        )
        .expect("parse salaries");
        crate::salaries::save_fanduel_salaries(&nfl.fanduel, &rows)
            .await
            .expect("save salaries");
        player_link::save_links(
            &nfl.store,
            &[PlayerLink {
                fd_player_id: Some(1),
                gsis_player_id: "00-MACK".into(),
                espn_player_id: None,
            }],
        )
        .await
        .expect("save links");
    }

    /// `NflData` for 2026 that syncs from `mock`.
    async fn mock_nfl_data(mock: &NflverseMock) -> TestNfl {
        TestNfl::new_with(Season(2026), |config| config.github_api_base = mock.uri()).await
    }

    const MOCK_GAMES_HEADER: &str =
        "game_id,season,game_type,week,gameday,gametime,away_team,away_score,home_team,home_score";
    const MOCK_PLAYERS_HEADER: &str =
        "gsis_id,espn_id,display_name,first_name,last_name,position,latest_team,headshot";
    /// The nflverse stats_player_week columns the ingest maps.
    const MOCK_STATS_HEADER: &str = "player_id,season,week,season_type,team,opponent_team,completions,attempts,passing_yards,passing_tds,passing_interceptions,passing_2pt_conversions,carries,rushing_yards,rushing_tds,rushing_2pt_conversions,receptions,targets,receiving_yards,receiving_tds,receiving_2pt_conversions,fumbles_lost_total,special_teams_tds,fumble_recovery_tds";

    /// The nflverse week-14 schedule row with a fixed kickoff. `gametime` is
    /// US Eastern, so the fixture kickoff sits in the Sunday slate window.
    fn mock_games_csv(gametime: &str) -> String {
        format!(
            "{MOCK_GAMES_HEADER}\n2026_{WEEK_NUM}_BUF_KC,2026,REG,{WEEK_NUM},2030-01-06,{gametime},KC,,BUF,\n"
        )
    }

    fn mock_players_csv(display_name: &str, espn_id: &str) -> String {
        format!("{MOCK_PLAYERS_HEADER}\n00-MACK,{espn_id},{display_name},Mack,Runner,RB,KC,\n")
    }

    /// One rushing stat row in the nflverse stats export's shape.
    fn mock_stats_csv(
        season: u16,
        week: u8,
        player_id: &str,
        team: &str,
        opponent: &str,
        rushing_yards: u32,
    ) -> String {
        format!(
            "{MOCK_STATS_HEADER}\n\
             {player_id},{season},{week},REG,{team},{opponent},\
             0,0,0,0,0,0,1,{rushing_yards},1,0,0,0,0,0,0,0,0,0\n"
        )
    }

    /// Wait until nflverse's refresh runner is idle with a fully
    /// successful last run. A partially failed sync also parks the runner in
    /// `Idle`, so this distinguishes committed syncs from failed ones.
    async fn wait_for_successful_sync(nfl: &NflData, what: &'static str) {
        poll_until(what, || async {
            matches!(
                nfl.nflverse.refresh_status(),
                RunnerState::Idle {
                    last: Some(LastRun { outcome: Ok(_), .. }),
                }
            )
        })
        .await;
    }

    #[tokio::test]
    async fn a_partial_sync_publishes_its_committed_assets() {
        let mock = NflverseMock::start().await;
        // pbp fails: the event reports a failed dataset alongside the
        // committed schedules, players and stats.
        mock.set_release(
            "schedules",
            vec![MockAsset::csv(
                "games.csv",
                RELEASE_AT_1,
                mock_games_csv("13:00"),
            )],
        );
        mock.set_release(
            "players",
            vec![MockAsset::csv(
                "players.csv",
                RELEASE_AT_1,
                mock_players_csv("Mack R. Runner", "4000001"),
            )],
        );
        mock.set_release(
            "weekly_rosters",
            vec![MockAsset::csv(
                "roster_weekly_2026.csv",
                RELEASE_AT_1,
                "season,week,team,position,full_name,last_name,gsis_id,espn_id,sleeper_id,rotowire_id\n\
                 2026,1,KC,RB,Mack Runner,Runner,00-MACK,,5001,6001\n",
            )],
        );
        mock.set_release(
            "stats_player",
            vec![MockAsset::csv(
                "stats_player_week_2026.csv",
                RELEASE_AT_1,
                mock_stats_csv(2026, WEEK_NUM - 1, "00-MACK", "KC", "BUF", 300),
            )],
        );
        mock.set_release(
            "pbp",
            vec![MockAsset::failing(
                "play_by_play_2026.csv",
                RELEASE_AT_1,
                500,
            )],
        );

        let nfl = mock_nfl_data(&mock).await;
        save_salaries(&nfl).await;
        nfl.start_background_tasks();
        assert!(
            nfl.snapshot().slates().next().is_none(),
            "nothing is synced yet"
        );

        // A partial refresh still publishes the committed 2026 schedules,
        // players, and stats assets.
        assert!(
            nfl.nflverse
                .request_refresh()
                .await
                .expect("request refresh"),
            "the runner was idle"
        );
        let fppg = score_player(&mack_stats(300)).total;
        poll_until("the committed 2026 assets published", || async {
            let snapshot = nfl.snapshot();
            snapshot
                .slate(&salaried_slate_id())
                .is_some_and(|slate| slate.kickoff == Some(KICKOFF))
                && snapshot
                    .player(&salaried_slate_id(), &mack_id())
                    .is_some_and(|mack| mack.fppg == fppg && mack.name == "Mack R. Runner")
        })
        .await;
        assert!(
            player_link::links_by_espn(nfl.store.reader())
                .await
                .unwrap()
                .contains_key("4000001"),
            "the sync filled Mack's missing ESPN id before publishing"
        );
        assert_eq!(
            player_link::links_by_sleeper(nfl.store.reader())
                .await
                .unwrap()
                .get("5001"),
            Some(&mack_id()),
            "and his Sleeper id"
        );
        assert_eq!(
            nfl.snapshot().slates().count(),
            1,
            "only the configured season"
        );
        nfl.stop_background_tasks();
    }

    #[tokio::test]
    async fn failed_irrelevant_sync_keeps_the_published_snapshot() {
        let mock = NflverseMock::start().await;
        mock.set_release(
            "schedules",
            vec![MockAsset::csv(
                "games.csv",
                RELEASE_AT_1,
                mock_games_csv("13:00"),
            )],
        );
        mock.set_release(
            "players",
            vec![MockAsset::csv(
                "players.csv",
                RELEASE_AT_1,
                mock_players_csv("Mack R. Runner", ""),
            )],
        );

        let nfl = mock_nfl_data(&mock).await;
        save_salaries(&nfl).await;
        nfl.start_background_tasks();
        assert!(
            nfl.nflverse
                .request_refresh()
                .await
                .expect("request refresh"),
            "the runner was idle"
        );
        wait_for_successful_sync(&nfl, "the initial sync succeeded").await;
        poll_until("the schedule published", || async {
            nfl.snapshot().slate(&salaried_slate_id()).is_some()
        })
        .await;
        let published = nfl.snapshot();

        // Every listed asset now fails: nothing this season can see commits.
        mock.set_release(
            "schedules",
            vec![MockAsset::failing("games.csv", RELEASE_AT_2, 500)],
        );
        mock.set_release(
            "players",
            vec![MockAsset::failing("players.csv", RELEASE_AT_2, 500)],
        );
        assert!(
            nfl.nflverse
                .request_refresh()
                .await
                .expect("request refresh"),
            "the runner was idle"
        );
        poll_until("the failed sync settled", || async {
            matches!(
                nfl.nflverse.refresh_status(),
                RunnerState::Idle {
                    last: Some(LastRun {
                        outcome: Err(_),
                        ..
                    }),
                }
            )
        })
        .await;
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(
            Arc::ptr_eq(&published, &nfl.snapshot()),
            "a failed irrelevant sync republished nothing"
        );
        nfl.stop_background_tasks();
    }

    #[tokio::test]
    async fn a_sync_with_nothing_new_shows_an_import_whose_publication_failed() {
        let mock = NflverseMock::start().await;
        mock.set_release(
            "schedules",
            vec![MockAsset::csv(
                "games.csv",
                RELEASE_AT_1,
                mock_games_csv("13:00"),
            )],
        );
        mock.set_release(
            "players",
            vec![MockAsset::csv(
                "players.csv",
                RELEASE_AT_1,
                mock_players_csv("Mack Runner", ""),
            )],
        );
        let nfl = mock_nfl_data(&mock).await;
        nfl.start_background_tasks();
        assert!(nfl.nflverse.request_refresh().await.unwrap());
        wait_for_successful_sync(&nfl, "the first sync succeeded").await;
        poll_until("the schedule's slate is stored", || async {
            !crate::slates::all(&nfl).await.unwrap().is_empty()
        })
        .await;
        // The first sync publishes under this lock, so it is finished with the store.
        drop(nfl.publication.lock().await);

        execute(&nfl, "ALTER TABLE slates RENAME TO slates_broken").await;
        let response = admin_server(Arc::clone(&nfl))
            .post("/nfl-data-admin/salary-imports")
            .multipart(salary_upload_form(WEEK_NUM, SALARIES_CSV))
            .await;
        response.assert_status(StatusCode::ACCEPTED);
        response.assert_text_contains("Saved, not shown yet");
        execute(&nfl, "ALTER TABLE slates_broken RENAME TO slates").await;
        let shown = || {
            nfl.snapshot()
                .player(&salaried_slate_id(), &mack_id())
                .is_some()
        };
        assert!(!shown());

        assert!(nfl.nflverse.request_refresh().await.unwrap());
        poll_until("the sync showed the import", || async { shown() }).await;
        nfl.stop_background_tasks();
    }

    #[tokio::test]
    async fn a_sync_backfills_projections_for_salaried_weeks_without_them() {
        let mock = NflverseMock::start().await;
        mock.set_release(
            "schedules",
            vec![MockAsset::csv(
                "games.csv",
                RELEASE_AT_1,
                mock_games_csv("13:00"),
            )],
        );
        let (espn, sleeper) = tokio::join!(FakeEspn::start(), FakeSleeper::start());
        let archive = SeasonWeek::new(Season(2026), Week(3)).unwrap();
        espn.project(&Projections {
            season_week: archive,
            player: &Player {
                espn_id: Some("4242".into()),
                ..factories::player("00-MACK", "Mack Runner")
            },
            rushing_yards: 100.0,
            defense: TeamAbbr::BUF,
            sacks: 2.0,
        });
        let nfl = TestNfl::new_with(Season(2026), |config| {
            config.github_api_base = mock.uri();
            config.espn = Some(espn_config(&espn));
            config.sleeper = Some(sleeper_config(&sleeper));
        })
        .await;
        nfl.start_background_tasks();
        // The start-up backfill finds no salaried week before this one arrives.
        tokio::time::sleep(Duration::from_millis(100)).await;
        let rows =
            crate::salaries::parse_fanduel_csv(&nfl.fanduel, archive, SALARIES_CSV.as_bytes())
                .expect("parse salaries");
        crate::salaries::save_fanduel_salaries(&nfl.fanduel, &rows)
            .await
            .expect("save salaries");
        tokio::time::sleep(Duration::from_millis(50)).await;
        let backfilled = async || {
            crate::store::projections::weeks(nfl.store.reader())
                .await
                .unwrap()
                .contains(&archive)
        };
        assert!(!backfilled().await, "only the sync asks for the new week");

        assert!(
            nfl.nflverse
                .request_refresh()
                .await
                .expect("request refresh")
        );
        poll_until("the sync backfilled the archive week", backfilled).await;
        nfl.stop_background_tasks();
    }
}
