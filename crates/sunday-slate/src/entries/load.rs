//! Loads the lineup page.

use nfl_data::slates::SlateId;
use time::OffsetDateTime;

use crate::avatars;
use crate::contests::ranking::rank_entries;
use crate::entries::lineup_view::{EntryPage, ScoreMeta, build_picks};
use crate::entries::ownership::compute_ownership;
use crate::entries::preview::{EntryPreview, build_preview};
use crate::entries::{EntryId, store};
use crate::fantasy_teams::store as fantasy_teams;
use crate::live::{self, Coverage};
use crate::{AppError, AppState, User};
use nfl_model::PlayerOrDefenseId;

/// Which lineup page a viewer gets.
pub enum EntryView {
    /// Scores: after kickoff, or the locked shell a non-owner sees before it.
    Scored(EntryPage),
    /// The owner's pre-kickoff review: salaries and schedule, no scores.
    Preview(EntryPreview),
}

impl EntryView {
    /// The `/contests/{id}` back target, shared by both pages.
    pub fn contest_id(&self) -> SlateId {
        match self {
            EntryView::Scored(p) => p.contest_id,
            EntryView::Preview(p) => p.contest_id,
        }
    }
}

pub async fn page(
    state: &AppState,
    viewer: &User,
    id: EntryId,
    now: OffsetDateTime,
) -> Result<EntryView, AppError> {
    let reader = state.db.reader();
    let entry = store::by_id(reader, id).await?.ok_or(AppError::NotFound)?;
    fantasy_teams::team_for_user(reader, entry.league_id, viewer.id)
        .await?
        .ok_or(AppError::NotFound)?;

    let snapshot_ref = state.nfl.snapshot();
    let slate = snapshot_ref
        .slate(&entry.slate_id)
        .ok_or(AppError::NotFound)?;
    let contest_name = slate.name.clone();

    let is_owner = entry.team.user_id == viewer.id;
    let kicked_off = slate.locked(now);

    if is_owner && !kicked_off {
        let values: Vec<PlayerOrDefenseId> = entry
            .lineup
            .to_slots()
            .into_iter()
            .map(|slot| slot.value)
            .collect();
        let avatars = avatars::by_id(&state.db, &values).await?;
        let (rows, spent) = build_preview(
            &entry.lineup,
            |id| snapshot_ref.player(&entry.slate_id, id).cloned(),
            |team| snapshot_ref.defense(&entry.slate_id, team).cloned(),
            &avatars,
        );
        return Ok(EntryView::Preview(EntryPreview {
            team_name: entry.team.name,
            owner_name: entry.team.owner_name,
            logo_url: entry.team.logo.map(|m| m.url()),
            contest_id: entry.slate_id,
            contest_name,
            rows,
            spent,
        }));
    }

    let (picks, rank, score) = if kicked_off {
        let ids = entry.lineup.player_ids().map(Clone::clone);
        let scores = snapshot_ref.slate_scores(&entry.slate_id, now);
        let stream_eligible = live::stream_eligible(state, &snapshot_ref, entry.slate_id, now);
        let names = state.nfl.identify(&ids).await?;
        let values: Vec<PlayerOrDefenseId> = entry
            .lineup
            .to_slots()
            .into_iter()
            .map(|slot| slot.value)
            .collect();
        let avatars = avatars::by_id(&state.db, &values).await?;
        let contest_entries = store::by_contest(reader, entry.slate_id, entry.league_id).await?;

        let ownership = compute_ownership(contest_entries.iter().map(|e| &e.lineup));
        let rank = rank_entries(
            &contest_entries,
            &snapshot_ref,
            entry.slate_id,
            scores.status,
            now,
        )
        .into_iter()
        .find(|row| row.id == id)
        .and_then(|row| row.rank);

        let pick_scores = live::lineup_picks(&snapshot_ref, entry.slate_id, &entry.lineup, now);
        let picks = build_picks(
            &entry.lineup,
            &names,
            &pick_scores,
            &snapshot_ref.scored_games(&entry.slate_id, now),
            |value| snapshot_ref.salaried_player(&entry.slate_id, value),
            &ownership,
            &avatars,
        );
        let lineup = live::sum_picks(pick_scores.iter().map(|(_, pick)| pick));
        let events_url = stream_eligible.then(|| format!("/entries/{}/events", id.0));
        let score = ScoreMeta::new(scores, lineup, picks.pregame_projection(), events_url);
        (Some(picks), rank, score)
    } else {
        (
            None,
            None,
            ScoreMeta {
                coverage: Coverage::Unavailable,
                events_url: None,
                active: false,
                delayed: false,
                official: false,
                live: None,
                pregame_projection: None,
            },
        )
    };

    Ok(EntryView::Scored(EntryPage {
        team_name: entry.team.name,
        owner_name: entry.team.owner_name,
        logo_url: entry.team.logo.map(|m| m.url()),
        contest_id: entry.slate_id,
        contest_name,
        rank,
        score,
        picks,
    }))
}
