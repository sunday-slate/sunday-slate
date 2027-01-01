use std::sync::Arc;
use std::time::Duration;

use nfl_fakes::FakeEspn;
use nfl_model::{
    DfsPosition, DfsPositionSlotType, Game, InjuryDesignation, NflPlayerId, Player, Season,
    SeasonWeek, TeamAbbr, Week,
};

use crate::store::player_link::{self, PlayerLink};
use crate::test::factories;
use crate::test::test_support::{TestNfl, espn_config, poll_until};
use crate::{NflData, Snapshot, salaries, slates};

const SEASON: Season = Season(2026);
const WEEK: u8 = 5;
const MACK: &str = "00-MACK";

fn mack() -> Player {
    Player {
        espn_id: Some("4242".into()),
        position: Some("RB".into()),
        ..factories::player(MACK, "Mack Runner")
    }
}

async fn load(nfl: &TestNfl) {
    let season_week = SeasonWeek {
        season: SEASON,
        week: Week(WEEK),
    };
    nfl.import(
        &[mack()],
        &[Game {
            game_id: "2026_05_BUF_KC".into(),
            season_week,
            kickoff: Some(time::macros::datetime!(2026 - 10 - 04 17:00 UTC)),
            home_team: TeamAbbr::BUF,
            away_team: TeamAbbr::KC,
            home_score: None,
            away_score: None,
        }],
    )
    .await;
    let csv = "\
Id,Position,First Name,Nickname,Last Name,FPPG,Played,Salary,Game,Team,Opponent,Injury Indicator,Injury Details,Tier,,,Roster Position
9001-1,RB,Mack,Mack Runner,Runner,,0,9000,KC@BUF,KC,BUF,,,,,,RB/FLEX
";
    let rows = salaries::parse_fanduel_csv(&nfl.fanduel, season_week, csv.as_bytes())
        .expect("parse salaries");
    salaries::save_fanduel_salaries(&nfl.fanduel, &rows)
        .await
        .expect("save salaries");
    player_link::save_links(
        &nfl.store,
        &[PlayerLink {
            fd_player_id: Some(1),
            gsis_player_id: MACK.into(),
            espn_player_id: Some("4242".into()),
        }],
    )
    .await
    .expect("save link");
    slates::populate_at(
        &nfl.nflverse,
        &nfl.store,
        SEASON,
        time::macros::datetime!(2026 - 09 - 01 12:00 UTC),
    )
    .await
    .expect("populate slates");
}

fn slate_id() -> slates::SlateId {
    slates::SlateId(
        i64::from(
            SeasonWeek {
                season: SEASON,
                week: Week(WEEK),
            }
            .encode(),
        ) * 10
            + 1,
    )
}

fn injury(snapshot: &Snapshot) -> Option<InjuryDesignation> {
    snapshot
        .player(&slate_id(), &NflPlayerId(MACK.into()))
        .expect("mack is built")
        .injury
}

async fn wait_for_injury(nfl: &NflData, expected: Option<InjuryDesignation>) {
    for _ in 0..500 {
        if injury(&nfl.snapshot()) == expected {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!(
        "injury never became {expected:?}; published {:?}",
        injury(&nfl.snapshot())
    );
}

// Reenablement avoids waiting thirty real minutes between mock responses.
async fn poll_again(nfl: &Arc<NflData>, espn: &FakeEspn) {
    nfl.stop_background_tasks();
    tokio::time::sleep(Duration::from_millis(50)).await;
    let before = espn.request_count().await;
    nfl.start_background_tasks();
    poll_until("ESPN is asked for injuries again", async || {
        espn.request_count().await > before
    })
    .await;
}

#[tokio::test]
async fn configured_source_publishes_and_preserves_injury_input() {
    let espn = FakeEspn::start().await;
    espn.report_injury(&mack(), "QUESTIONABLE");
    let nfl = TestNfl::new_with(SEASON, |config| config.espn = Some(espn_config(&espn))).await;
    assert_eq!(espn.request_count().await, 0, "connect makes no request");
    load(&nfl).await;
    nfl.rebuild_snapshot().await.expect("initial rebuild");
    assert_eq!(injury(&nfl.snapshot()), None);

    nfl.start_background_tasks();
    wait_for_injury(&nfl, Some(InjuryDesignation::Questionable)).await;

    nfl.rebuild_snapshot().await.expect("rebuild");
    assert_eq!(
        injury(&nfl.snapshot()),
        Some(InjuryDesignation::Questionable)
    );

    espn.stop_answering();
    poll_again(&nfl, &espn).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    nfl.rebuild_snapshot()
        .await
        .expect("rebuild after the failed poll");
    assert_eq!(
        injury(&nfl.snapshot()),
        Some(InjuryDesignation::Questionable),
        "a failed poll leaves the accepted report as the retained input"
    );

    let old = nfl.snapshot();
    espn.report_injury(&mack(), "ACTIVE");
    poll_again(&nfl, &espn).await;
    wait_for_injury(&nfl, None).await;
    assert_eq!(
        injury(&old),
        Some(InjuryDesignation::Questionable),
        "published snapshots are immutable"
    );
    let cleared = nfl.snapshot();
    assert_eq!(
        cleared
            .salaried_players_for_position(
                &slate_id(),
                &DfsPositionSlotType::Position(DfsPosition::Rb)
            )
            .first()
            .expect("mack fills the bucket")
            .injury,
        None
    );
}

#[tokio::test]
async fn handles_without_a_source_never_poll() {
    let nfl = TestNfl::new(SEASON).await;
    assert!(nfl.injuries.feed.poller.is_none(), "the source is disabled");
    load(&nfl).await;
    nfl.rebuild_snapshot().await.expect("rebuild");
    nfl.start_background_tasks();
    tokio::task::yield_now().await;
    assert!(nfl.injury_report().is_none(), "no source means no input");
    assert_eq!(injury(&nfl.snapshot()), None);
}

#[tokio::test]
async fn espn_reports_the_injuries() {
    let espn = FakeEspn::start().await;
    espn.set_fantasy(include_str!("../espn/samples/fantasy.json"));
    let nfl = TestNfl::new_with(SEASON, |config| {
        config.espn = Some(espn_config(&espn));
    })
    .await;
    nfl.start_background_tasks();
    poll_until("ESPN's injuries arrive", async || {
        nfl.injury_report().is_some()
    })
    .await;

    let report = nfl.injury_report().unwrap();
    let designations: Vec<_> = report
        .entries
        .iter()
        .map(|entry| (entry.espn_id.0.as_str(), entry.designation))
        .collect();
    assert_eq!(
        designations,
        [
            ("3916387", InjuryDesignation::InjuredReserve),
            ("4360939", InjuryDesignation::Out),
            ("4608686", InjuryDesignation::Doubtful),
            ("4569173", InjuryDesignation::Questionable),
        ]
    );
}
