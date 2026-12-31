//! Loads the data of the contest pages.

use std::collections::HashSet;
use std::sync::Arc;

use nfl_data::slates::SlateId;
use nfl_data::{ScoreStatus, Snapshot};
use time::OffsetDateTime;

use crate::contests::ranking::{entrants, rank_entries};
use crate::contests::view::{
    ContestDetails, Upcoming, contest_score_meta, game_rows, mark_my_entry, rows_in_entry_order,
    waiting_rows,
};
use crate::entries::store as entries_store;
use crate::fantasy_teams::FantasyTeamId;
use crate::fantasy_teams::store as fantasy_teams_store;
use crate::live::{self, Coverage};
use crate::{AppError, AppState};

pub struct OfficialResults {
    pub snapshot: Arc<Snapshot>,
    pub slates: HashSet<SlateId>,
}

pub async fn official_contest_weeks(
    state: &AppState,
    now: OffsetDateTime,
) -> Result<OfficialResults, AppError> {
    let snapshot = state.nfl.snapshot();
    let slates = snapshot
        .slates()
        .filter(|slate| snapshot.score_status(&slate.id, now) == ScoreStatus::Official)
        .map(|slate| slate.id)
        .collect();
    Ok(OfficialResults { snapshot, slates })
}

pub async fn details_for_league(
    state: &AppState,
    league_id: i64,
    viewer: Option<FantasyTeamId>,
    id: SlateId,
    now: OffsetDateTime,
) -> Result<Option<ContestDetails>, AppError> {
    let snapshot = state.nfl.snapshot();
    let Some(slate) = snapshot.slate(&id) else {
        return Ok(None);
    };
    let name = slate.name.clone();
    let games = snapshot.games_for_slate(&id);

    let entries = entries_store::by_contest(state.db.reader(), id, league_id).await?;

    let upcoming = slate.upcoming(now);

    let scores = snapshot.slate_scores(&id, now);
    let stream_eligible = live::stream_eligible(state, &snapshot, id, now);
    let my_entry = viewer.and_then(|team| {
        entries
            .iter()
            .find(|e| e.fantasy_team == team)
            .map(|e| e.id)
    });
    let mut rows = if upcoming {
        rows_in_entry_order(entrants(&entries, |_| None), my_entry)
    } else {
        rank_entries(&entries, &snapshot, id, scores.status, now)
    };
    if !upcoming {
        let _ = mark_my_entry(&mut rows, my_entry);
    }

    let waiting = if upcoming {
        let entered: HashSet<FantasyTeamId> = entries.iter().map(|e| e.fantasy_team).collect();
        let teams = fantasy_teams_store::by_league(state.db.reader(), league_id).await?;
        waiting_rows(teams, &entered, viewer)
    } else {
        Vec::new()
    };

    let events_url =
        stream_eligible.then(|| format!("/contests/{}/events?league_id={league_id}", id.0));
    let coverage: Vec<Coverage> = rows.iter().map(|row| row.coverage).collect();
    let score = contest_score_meta(scores, &coverage, events_url);
    Ok(Some(ContestDetails {
        name,
        entries_open: upcoming,
        games: if upcoming {
            game_rows(games)
        } else {
            Vec::new()
        },
        rows,
        waiting,
        upcoming: Upcoming::new(slate, now),
        my_entry,
        score,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contests::view::tests::{KICKOFF, game};
    use crate::tests as test_support;
    use crate::tests::TestApp;
    use crate::tests::factories::{self, TeamOptions};
    use nfl_model::{Game, Season, SeasonWeek, Week};

    async fn publish_week1(app: &TestApp) -> SlateId {
        let week = SeasonWeek {
            season: Season(2026),
            week: Week(1),
        };
        let game = Game {
            season_week: week,
            ..game("2026_01_BUF_KC", "BUF", "KC", Some(KICKOFF))
        };
        test_support::publish_slate(app, week, &[game], &[]).await
    }

    #[tokio::test]
    async fn details_none_for_unknown_contest() {
        let app = TestApp::new().await;
        let pool = app.pool.clone();
        let fixture = factories::team(&pool, TeamOptions::default()).await;
        let details =
            details_for_league(&app.state(), fixture.league.id, None, SlateId(999), KICKOFF)
                .await
                .expect("assemble");
        assert!(details.is_none());
    }

    #[tokio::test]
    async fn details_excludes_other_leagues() {
        let app = TestApp::new().await;
        let pool = app.pool.clone();
        let mine = factories::team(&pool, TeamOptions::default()).await;
        let other = factories::team(&pool, TeamOptions::default()).await;
        let wk1 = publish_week1(&app).await;
        factories::full_entry(&pool, wk1, other.team.id, "00-B").await;

        let details = details_for_league(&app.state(), mine.league.id, None, wk1, KICKOFF)
            .await
            .expect("assemble")
            .expect("contest exists");
        assert!(details.rows.is_empty(), "other league's entries invisible");
    }

    #[tokio::test]
    async fn entries_close_and_the_score_stream_opens_at_the_same_instant() {
        let app = TestApp::live().await;
        let team = factories::team(&app.pool, TeamOptions::default()).await;
        let wk1 = publish_week1(&app).await;
        let details = async |now| {
            details_for_league(&app.state(), team.league.id, None, wk1, now)
                .await
                .expect("assemble")
                .expect("contest exists")
        };

        let before = details(KICKOFF - time::Duration::SECOND).await;
        assert!(before.entries_open);
        assert_eq!(before.score.events_url, None);

        let kickoff = details(KICKOFF).await;
        assert!(!kickoff.entries_open);
        assert!(kickoff.score.events_url.is_some());
    }
}
