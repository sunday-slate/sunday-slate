//! The contest page's player list: the slate's players with points, highest
//! score first.

use std::cmp::Ordering;

use nfl_data::salaried_players::SalariedPlayer;
use nfl_data::slates::SlateId;
use nfl_data::{DfsPosition, ScoreStatus};
use strum::IntoEnumIterator;
use time::OffsetDateTime;

use crate::avatars;
use crate::contests::service::{ContestScoreMeta, contest_score_meta};
use crate::entries::PlayerOrDefenseId;
use crate::entries::service::{SlotRow, compute_ownership};
use crate::entries::store as entries_store;
use crate::live::{self, Coverage};
use crate::scoring;
use crate::{AppError, AppState};

pub struct ContestPlayers {
    pub contest_name: String,
    pub rows: Vec<PlayerRow>,
    pub score: ContestScoreMeta,
}

pub struct PlayerRow {
    pub id: PlayerOrDefenseId,
    pub pick: SlotRow,
    /// Orders level scores while the slate is live.
    projected: Option<f64>,
}

/// `position` narrows the list. `None` when the slate is unknown.
pub async fn for_contest(
    state: &AppState,
    league_id: i64,
    id: SlateId,
    position: Option<DfsPosition>,
    now: OffsetDateTime,
) -> Result<Option<ContestPlayers>, AppError> {
    let snapshot = state.nfl.snapshot();
    let Some(slate) = snapshot.slate(&id) else {
        return Ok(None);
    };
    let scores = snapshot.slate_scores(&id, now);
    let games = snapshot.scored_games(&id, now);

    let salaried: Vec<&SalariedPlayer> = DfsPosition::iter()
        .filter(|candidate| position.is_none_or(|only| only == *candidate))
        .flat_map(|position| snapshot.salaried_players_for_position(&id, &position.into()))
        .collect();
    let ids: Vec<PlayerOrDefenseId> = salaried.iter().map(|player| player.pick_id()).collect();
    let avatars = avatars::by_id(&state.db, &ids).await?;

    let entries = entries_store::by_contest(state.db.reader(), id, league_id).await?;
    let ownership = compute_ownership(entries.iter().map(|entry| &entry.lineup));

    let mut rows: Vec<PlayerRow> = salaried
        .into_iter()
        .zip(ids)
        .map(|(player, pick)| {
            let score = snapshot.pick_score(&id, &pick, now);
            let drafted = (!entries.is_empty()).then(|| ownership.pick(&pick).unwrap_or(0.0));
            PlayerRow {
                pick: SlotRow::for_player(player, avatars.get(&pick), &games, &score, drafted),
                projected: score
                    .projected_points
                    .filter(|_| scores.status == ScoreStatus::Live),
                id: pick,
            }
        })
        .collect();

    // Missing scores count against coverage even though they are not listed.
    let coverage: Vec<Coverage> = rows.iter().map(|row| row.pick.coverage).collect();
    rows.retain(|row| {
        row.pick
            .points()
            .is_some_and(|points| scoring::hundredths(points) != 0)
    });
    rows.sort_by(best_first);

    let events_url = live::stream_eligible(state, &snapshot, id, now).then(|| {
        let filter = position.map_or_else(String::new, |position| {
            format!("&position={}", String::from(position))
        });
        format!(
            "/contests/{}/players/events?league_id={league_id}{filter}",
            id.0
        )
    });
    Ok(Some(ContestPlayers {
        contest_name: slate.name.clone(),
        score: contest_score_meta(scores, &coverage, events_url),
        rows,
    }))
}

/// Best score first. Projection, then salary, orders players on level scores.
fn best_first(a: &PlayerRow, b: &PlayerRow) -> Ordering {
    points_desc(a.pick.points(), b.pick.points())
        .then_with(|| points_desc(a.projected, b.projected))
        .then_with(|| b.pick.salary().cmp(&a.pick.salary()))
        .then_with(|| a.pick.name.cmp(&b.pick.name))
}

/// Scores that display the same compare equal, so ties reach the next key.
fn points_desc(a: Option<f64>, b: Option<f64>) -> Ordering {
    let hundredths = |points: Option<f64>| points.map(scoring::hundredths);
    hundredths(b).cmp(&hundredths(a))
}
