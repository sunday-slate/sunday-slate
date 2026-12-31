use askama::Template;
use axum::extract::{Path, Query, State};
use axum::response::Html;
use serde::Deserialize;
use time::OffsetDateTime;

use crate::chrome::Chrome;
use crate::entries::RosterSlot;
use crate::fantasy_teams::{FantasyTeamId, MaybeTeam};
use crate::players::service::{self, PlayerPage, SlateWeek};
use crate::web::local_path;
use crate::{AppError, AppState};
use nfl_data::slates::SlateId;
use nfl_model::NflPlayerId;

#[derive(Template)]
#[template(path = "players/show.html")]
struct ShowView {
    page: PlayerPage,
    chrome: Chrome,
}

#[derive(Deserialize)]
pub struct ShowQuery {
    back: Option<String>,
    /// The roster slot whose picker opened the page.
    slot: Option<String>,
}

pub async fn show(
    State(state): State<AppState>,
    MaybeTeam(team): MaybeTeam,
    Path((id, gsis_id)): Path<(i64, String)>,
    Query(query): Query<ShowQuery>,
) -> Result<Html<String>, AppError> {
    let (slate, player) = (SlateId(id), NflPlayerId(gsis_id));
    let slot = query.slot.and_then(|slot| slot.parse::<RosterSlot>().ok());
    let back = local_path(query.back).unwrap_or_else(|| format!("/contests/{id}"));
    let league = team.as_ref().map(|team| team.league_id);
    let now = OffsetDateTime::now_utc();
    let mut page = service::player_page(&state, slate, player.clone(), league, now).await?;
    if let (Some(team), Some(slot)) = (team, slot) {
        page.draft =
            service::draft_action(&state, FantasyTeamId(team.id), slate, slot, player, now).await?;
    }
    Ok(Html(
        ShowView {
            page,
            chrome: Chrome::focused("Player", back),
        }
        .render()?,
    ))
}
