//! The draft-entry editor's HTTP handlers: the editor page, the per-slot
//! pick page, and the set / clear / save / discard mutations.

#[cfg(test)]
use crate::draft_entry::service::CapState;
use axum::Form;
use std::str::FromStr;

use askama::Template;
use axum::Router;
use axum::extract::{Path, State};
use axum::response::{Html, Response};
use axum::routing::{get, post};
use axum_htmx::HxRequest;
use serde::Deserialize;
use time::OffsetDateTime;

use crate::chrome::Chrome;
use crate::draft_entry::service::{self, EditorPage, SlotChoice};
use crate::entries::RosterSlot;
use crate::entries::lineup_view::PickInfo;
use crate::fantasy_teams::{CurrentTeam, FantasyTeamId};
use crate::web::redirect;
use crate::{AppError, AppState};
use nfl_data::slates::SlateId;
use nfl_model::Game;

/// Routes for the draft-entry editor.
pub fn router() -> Router<AppState> {
    Router::new()
        .route("/contests/{id}/draft-entry", get(editor))
        .route(
            "/contests/{id}/draft-entry/{slot}",
            get(pick).post(set_slot),
        )
        .route("/contests/{id}/draft-entry/{slot}/clear", post(clear_slot))
        .route("/contests/{id}/draft-entry/save", post(save))
        .route("/contests/{id}/draft-entry/discard", post(discard))
}

/// The `{slot}` path segment: the strum names are UPPERCASE-only.
fn parse_slot(slot: &str) -> Result<RosterSlot, AppError> {
    RosterSlot::from_str(slot).map_err(|_| AppError::NotFound)
}

#[derive(Template)]
#[template(path = "draft_entry/editor.html")]
struct EditorView {
    page: EditorPage,
    chrome: Chrome,
    contest_id: i64,
}

impl EditorView {
    /// Where a player page opened from the editor closes to.
    fn back(&self) -> String {
        format!("/contests/{}/draft-entry", self.contest_id)
    }

    /// The player page for a filled slot, with the slot context used by the picker.
    fn detail_href(&self, info: &PickInfo, slot: &RosterSlot) -> Option<String> {
        let href = info.detail_href(self.contest_id, &self.back())?;
        Some(format!("{href}&slot={}", *slot))
    }
}

/// The full editor page: cap band, the nine slot rows, save/discard footer.
pub async fn editor(
    State(state): State<AppState>,
    CurrentTeam(team): CurrentTeam,
    Path(id): Path<i64>,
) -> Result<Html<String>, AppError> {
    let page = service::editor_page(
        &state,
        FantasyTeamId(team.id),
        team.name,
        SlateId(id),
        OffsetDateTime::now_utc(),
    )
    .await?;
    let chrome = Chrome::focused("Edit Lineup", format!("/contests/{id}"));
    Ok(Html(
        EditorView {
            page,
            chrome,
            contest_id: id,
        }
        .render()?,
    ))
}

#[derive(Template)]
#[template(path = "draft_entry/picks.html")]
struct PickView<'a> {
    chrome: Chrome,
    contest_id: i64,
    slot: RosterSlot,
    choices: Vec<SlotChoice>,
    games: &'a [Game],
}

impl PickView<'_> {
    /// Where a player page opened from the picker closes to.
    fn back(&self) -> String {
        picker_path(self.contest_id, self.slot)
    }

    /// The candidate's player page, which offers to fill this slot.
    fn detail_href(&self, info: &PickInfo) -> Option<String> {
        let href = info.detail_href(self.contest_id, &self.back())?;
        Some(format!("{href}&slot={}", self.slot))
    }
}

/// The picker for one slot; posting a pick to it fills the slot.
pub fn picker_path(contest_id: i64, slot: RosterSlot) -> String {
    format!("/contests/{contest_id}/draft-entry/{slot}")
}

/// The candidate list for one slot, its own page: "Select QB" in the bar and
/// an X that closes back to the editor.
pub async fn pick(
    State(state): State<AppState>,
    CurrentTeam(team): CurrentTeam,
    Path((id, slot)): Path<(i64, String)>,
) -> Result<Html<String>, AppError> {
    let slot = parse_slot(&slot)?;
    let slate_id = SlateId(id);
    let page = service::pick_page(
        &state,
        FantasyTeamId(team.id),
        slate_id,
        slot,
        OffsetDateTime::now_utc(),
    )
    .await?;
    let chrome = Chrome::focused(
        format!("Select {}", slot.position_label()),
        format!("/contests/{id}/draft-entry"),
    );
    Ok(Html(
        PickView {
            chrome,
            contest_id: id,
            slot,
            choices: page.choices,
            games: page.snapshot.games_for_slate(&slate_id),
        }
        .render()?,
    ))
}

#[derive(Deserialize)]
pub struct SetSlotForm {
    value: String,
}

/// Place a pick in a slot (`gsis_id` for players, `team_abbr` for DEF), then
/// back to the editor.
pub async fn set_slot(
    HxRequest(is_htmx): HxRequest,
    State(state): State<AppState>,
    CurrentTeam(team): CurrentTeam,
    Path((id, slot)): Path<(i64, String)>,
    Form(form): Form<SetSlotForm>,
) -> Result<Response, AppError> {
    let slot = parse_slot(&slot)?;
    let contest_id = SlateId(id);
    let value = slot.parse_value(form.value).map_err(AppError::BadRequest)?;
    service::set_slot(
        &state,
        FantasyTeamId(team.id),
        contest_id,
        slot,
        value,
        OffsetDateTime::now_utc(),
    )
    .await?;
    Ok(redirect(is_htmx, format!("/contests/{id}/draft-entry")))
}

/// Empty a slot, removing its pick from the draft.
pub async fn clear_slot(
    HxRequest(is_htmx): HxRequest,
    State(state): State<AppState>,
    CurrentTeam(team): CurrentTeam,
    Path((id, slot)): Path<(i64, String)>,
) -> Result<Response, AppError> {
    let slot = parse_slot(&slot)?;
    service::clear_slot(
        &state,
        FantasyTeamId(team.id),
        SlateId(id),
        slot,
        OffsetDateTime::now_utc(),
    )
    .await?;
    Ok(redirect(is_htmx, format!("/contests/{id}/draft-entry")))
}

/// Commit the draft as a real entry, then go to it.
pub async fn save(
    HxRequest(is_htmx): HxRequest,
    State(state): State<AppState>,
    CurrentTeam(team): CurrentTeam,
    Path(id): Path<i64>,
) -> Result<Response, AppError> {
    let entry_id = service::save(
        &state,
        FantasyTeamId(team.id),
        SlateId(id),
        OffsetDateTime::now_utc(),
    )
    .await?;
    Ok(redirect(is_htmx, format!("/entries/{}", entry_id.0)))
}

/// Abandon the draft and return to the contest.
pub async fn discard(
    HxRequest(is_htmx): HxRequest,
    State(state): State<AppState>,
    CurrentTeam(team): CurrentTeam,
    Path(id): Path<i64>,
) -> Result<Response, AppError> {
    service::discard(&state, FantasyTeamId(team.id), SlateId(id)).await?;
    Ok(redirect(is_htmx, format!("/contests/{id}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::draft_entry::service::EditorSlotRow;
    use crate::entries::RosterSlot;
    use crate::tests::factories;
    use nfl_data::salaried_players::SalariedPlayer;
    use nfl_model::{DfsPosition, InjuryDesignation, NflPlayerId, TeamAbbr};
    use std::sync::Arc;
    use strum::IntoEnumIterator;
    use time::macros::datetime;

    /// A KC pick priced at `salary`, kicking off at 1:00pm Eastern.
    fn salaried(
        name: &str,
        position: DfsPosition,
        salary: u32,
        pace: Option<(f64, u32)>,
    ) -> SalariedPlayer {
        SalariedPlayer {
            id: (!position.is_defense()).then(|| NflPlayerId(format!("00-{name}"))),
            game: Arc::new(factories::game_at(
                "2025_01_BUF_KC",
                1,
                datetime!(2025-09-07 13:00 -4),
            )),
            name: name.into(),
            position,
            team: TeamAbbr::KC,
            salary,
            games_played: pace.map_or(0, |(_, games)| u8::try_from(games).unwrap_or(0)),
            fppg: pace.map_or(0.0, |(avg, _)| avg),
            injury: None,
            projected_points: None,
            projected_points_allowed: None,
            scored_stats: None,
        }
    }

    fn player_info(name: &str, salary: i64, pace: Option<(f64, u32)>) -> PickInfo {
        PickInfo::new(salaried(name, DfsPosition::Qb, salary as u32, pace), None)
    }

    fn empty_page() -> EditorPage {
        EditorPage {
            contest_name: "Week 1".into(),
            team_name: "Sunday Funday".into(),
            cap: CapState {
                filled: 0,
                remaining: 60_000,
                per_open: 6_666,
            },
            slots: RosterSlot::iter()
                .map(|slot| EditorSlotRow {
                    slot,
                    picked: false,
                    info: None,
                })
                .collect(),
            locked: false,
            entry_id: None,
        }
    }

    #[test]
    fn editor_header_offers_save_and_footer_is_in_flow() {
        let mut page = empty_page();
        page.cap.filled = 9;
        page.cap.remaining = 0;
        let html = EditorView {
            page,
            chrome: Chrome::focused("Edit Lineup", "/contests/1"),
            contest_id: 1,
        }
        .render()
        .expect("editor renders");
        assert!(
            html.contains(r#"hx-post="/contests/1/draft-entry/save""#),
            "save action present: {html}"
        );
        assert!(
            html.matches("draft-entry/save").count() == 2,
            "save posts from both header and footer once saveable: {html}"
        );
        assert!(
            !html.contains("sticky bottom-0"),
            "the action footer is in flow, not sticky: {html}"
        );
        assert!(
            html.contains("hx-confirm"),
            "discard asks for confirmation: {html}"
        );
    }

    fn render_band(page: EditorPage) -> String {
        let html = EditorView {
            page,
            chrome: Chrome::focused("Edit Lineup", "/contests/1"),
            contest_id: 1,
        }
        .render()
        .expect("editor renders");
        crate::tests::utils::text_after(&html, "sticky top-14", r#"<div class="pick-list">"#)
            .to_string()
    }

    #[test]
    fn editor_band_totals_the_picks_so_far_beside_the_salary() {
        let pick = |row: &mut EditorSlotRow, projected: Option<f64>| {
            let mut player = salaried("A", DfsPosition::Qb, 5_000, None);
            player.projected_points = projected;
            row.picked = true;
            row.info = Some(PickInfo::new(player, None));
        };
        let mut page = empty_page();
        pick(&mut page.slots[0], Some(18.44));
        pick(&mut page.slots[1], Some(7.24));
        page.cap.filled = 2;
        page.cap.remaining = 50_000;
        page.cap.per_open = 7_142;
        let band = render_band(page);
        assert!(
            band.contains(r#"title="Pregame projection"><span class="sr-only">Pregame projection </span>25.6</div>"#),
            "the open positions do not star the shown projections' total: {band}"
        );
        assert!(
            band.contains(r#"$7,142 per open · <span aria-hidden="true">7 left</span><span class="sr-only">7 positions left to fill</span>"#),
            "the cap note shares the small line with the short count: {band}"
        );

        let mut page = empty_page();
        pick(&mut page.slots[0], Some(18.44));
        pick(&mut page.slots[1], None);
        // A stored pick the slate no longer prices is still a pick.
        page.slots[2].picked = true;
        page.cap.filled = 3;
        let band = render_band(page);
        assert!(
            band.contains(r#"title="Pregame projection for 1 of 3 picks"><span class="sr-only">Pregame projection for 1 of 3 picks </span>18.4*</div>"#),
            "unprojected picks star the total: {band}"
        );

        let mut page = empty_page();
        for row in &mut page.slots {
            pick(row, Some(10.0));
        }
        page.cap.filled = 9;
        page.cap.remaining = 0;
        let band = render_band(page);
        assert!(band.contains(">90.0</div>"), "{band}");
        assert!(
            band.contains(r#"tabular-nums text-base-content/50">All positions filled</div>"#),
            "a full lineup's small line says so: {band}"
        );
    }

    #[test]
    fn editor_hides_the_header_save_until_saveable() {
        let html = EditorView {
            page: empty_page(),
            chrome: Chrome::focused("Edit Lineup", "/contests/1"),
            contest_id: 1,
        }
        .render()
        .expect("editor renders");
        assert!(
            html.matches("draft-entry/save").count() == 1,
            "only the footer posts save while the draft can't save: {html}"
        );
        assert!(
            html.contains("9 positions left to fill"),
            "the save blocker echoes in the salary band: {html}"
        );
        assert!(
            html.contains("$6,666 per open"),
            "with no total the cap note keeps the top right: {html}"
        );
        assert!(!html.contains("Pregame projection"), "{html}");
    }

    #[test]
    fn editor_renders_empty() {
        EditorView {
            page: empty_page(),
            chrome: Chrome::focused("Edit Lineup", "/contests/1"),
            contest_id: 1,
        }
        .render()
        .expect("editor renders with no picks");
    }

    #[test]
    fn editor_renders_filled_over_cap_locked() {
        let mut page = empty_page();
        page.cap.remaining = -1_200;
        page.cap.per_open = 0;
        page.cap.filled = 9;
        page.locked = true;
        page.slots = RosterSlot::iter()
            .map(|slot| EditorSlotRow {
                slot,
                picked: true,
                info: Some(player_info(
                    &format!("Player {slot}"),
                    6_800,
                    Some((15.5, 3)),
                )),
            })
            .collect();
        EditorView {
            page,
            chrome: Chrome::focused("Edit Lineup", "/contests/1"),
            contest_id: 1,
        }
        .render()
        .expect("editor renders a full locked lineup");
    }

    #[test]
    fn picks_flag_an_unaffordable_salary_in_red() {
        let html = pick_view(
            RosterSlot::Qb,
            vec![SlotChoice {
                is_picked: false,
                over_cap: true,
                info: player_info("Quinn Back", 8_000, Some((20.5, 2))),
            }],
        )
        .render()
        .expect("picks render");
        assert!(
            html.contains(r#"text-error">$8,000"#),
            "unaffordable salary shows red: {html}"
        );
    }

    #[test]
    fn picks_renders_the_def_slot() {
        let info = PickInfo::new(salaried("KC DST", DfsPosition::Dst, 4_000, None), None);
        pick_view(
            RosterSlot::Def,
            vec![SlotChoice {
                is_picked: true,
                over_cap: false,
                info,
            }],
        )
        .render()
        .expect("def picks partial renders");
    }

    #[test]
    fn pick_rows_show_the_report_designation() {
        let info = |name: &str, injury: Option<InjuryDesignation>| {
            PickInfo::new(
                SalariedPlayer {
                    injury,
                    ..salaried(name, DfsPosition::Qb, 7_500, None)
                },
                None,
            )
        };
        let html = pick_view(
            RosterSlot::Qb,
            vec![
                qb_choice("Adjusted"),
                SlotChoice {
                    info: info("Questionable", Some(InjuryDesignation::Questionable)),
                    ..qb_choice("Questionable")
                },
                SlotChoice {
                    info: info("Benched", Some(InjuryDesignation::InjuredReserve)),
                    ..qb_choice("Benched")
                },
            ],
        )
        .render()
        .expect("picks render");
        assert!(
            html.contains(r#"title="Questionable" aria-label="Questionable""#)
                && html.contains(">Q</span>"),
            "the injured carry their short code: {html}"
        );
        assert!(html.contains(">IR</span>"), "IR shows its two-letter code");
        let adjusted = html.find("Adjusted").unwrap();
        let questionable = html.find("Questionable").unwrap();
        let benched = html.find("Benched").unwrap();
        assert!(
            adjusted < questionable && questionable < benched,
            "each chip sits with its own row: {html}"
        );
    }

    #[test]
    fn pick_rows_show_the_projection_or_a_dash() {
        let info = |name: &str, projected_points| {
            PickInfo::new(
                SalariedPlayer {
                    projected_points,
                    ..salaried(name, DfsPosition::Qb, 7_500, None)
                },
                None,
            )
        };
        let projected_cell = |html: &str, name: &str| {
            let row = &html[html.find(name).expect("row")..];
            let label = row.find(">Proj<").expect("Proj column");
            let cell = &row[..label];
            cell[cell.rfind("text-base-content/80\">").expect("value") + 22..]
                .split('<')
                .next()
                .unwrap()
                .to_string()
        };
        let html = pick_view(
            RosterSlot::Qb,
            vec![
                SlotChoice {
                    info: info("Projected", Some(18.36)),
                    ..qb_choice("Projected")
                },
                SlotChoice {
                    info: info("Unprojected", None),
                    ..qb_choice("Unprojected")
                },
            ],
        )
        .render()
        .expect("picks render");
        assert_eq!(projected_cell(&html, "Projected"), "18.4");
        assert_eq!(
            projected_cell(&html, "Unprojected"),
            "—",
            "a missing projection is a dash, never 0"
        );
    }

    #[test]
    fn editor_renders_swap_control_only_on_filled_slots() {
        let mut page = empty_page();
        page.cap.filled = 1;
        for row in &mut page.slots {
            if row.slot == RosterSlot::Qb {
                row.info = Some(player_info("Quinn Back", 8_000, Some((20.5, 2))));
            }
        }
        let html = EditorView {
            page,
            chrome: Chrome::focused("Edit Lineup", "/contests/1"),
            contest_id: 7,
        }
        .render()
        .expect("editor renders with a filled slot");
        assert!(
            html.contains(r#"aria-label="Swap QB""#),
            "a filled slot gets a swap control: {html}"
        );
        assert!(
            !html.contains(r#"aria-label="Swap RB1""#),
            "an empty slot offers select, not swap: {html}"
        );
        assert!(
            !html.contains("/clear"),
            "clearing lives in the picker, not on the lineup rows: {html}"
        );
        assert!(html.contains("1:00pm"), "kickoff time shown: {html}");
    }

    #[test]
    fn picks_renders_remove_control_only_on_the_current_pick() {
        let html = pick_view(
            RosterSlot::Qb,
            vec![
                SlotChoice {
                    is_picked: true,
                    over_cap: false,
                    info: player_info("Quinn Back", 8_000, Some((20.5, 2))),
                },
                SlotChoice {
                    is_picked: false,
                    over_cap: false,
                    info: player_info("Ryan Arm", 7_500, None),
                },
            ],
        )
        .render()
        .expect("picks partial renders");
        assert_eq!(
            html.matches("/contests/1/draft-entry/QB/clear").count(),
            1,
            "exactly the current pick gets a remove control: {html}"
        );
        assert!(
            !html.contains("Selected"),
            "the badge is replaced by a remove control: {html}"
        );
    }

    fn pick_view(slot: RosterSlot, choices: Vec<SlotChoice>) -> PickView<'static> {
        PickView {
            chrome: Chrome::focused(
                format!("Select {}", slot.position_label()),
                "/contests/1/draft-entry",
            ),
            contest_id: 1,
            slot,
            choices,
            games: &[],
        }
    }

    fn qb_choice(name: &str) -> SlotChoice {
        SlotChoice {
            is_picked: false,
            over_cap: false,
            info: player_info(name, 7_500, None),
        }
    }

    #[test]
    fn picks_offer_a_search_that_swaps_the_header() {
        let html = pick_view(RosterSlot::Qb, vec![qb_choice("Quinn Back")])
            .render()
            .expect("picks render");
        assert!(
            html.contains(r#"aria-label="Search""#),
            "the idle header offers a search control: {html}"
        );
        assert!(
            html.contains(r#"placeholder="Search QBs""#),
            "the field names what it searches: {html}"
        );
        assert!(
            html.contains(r#"aria-label="Clear search""#) && html.contains(">Cancel<"),
            "the open search offers both clear and cancel: {html}"
        );
        assert!(
            html.contains(r#"aria-label="Back""#) && html.contains("ph-caret-left"),
            "the picker pops back rather than closing: {html}"
        );
    }

    #[test]
    fn picks_tag_every_row_with_its_lowercased_name() {
        let mut picked = qb_choice("Quinn Back");
        picked.is_picked = true;
        let html = pick_view(RosterSlot::Qb, vec![picked, qb_choice("Ryan Arm")])
            .render()
            .expect("picks render");
        assert!(
            html.contains(r#"data-name="quinn back""#),
            "the current pick filters like any other row: {html}"
        );
        assert!(
            html.contains(r#"data-name="ryan arm""#),
            "unpicked rows carry their name too: {html}"
        );
    }

    #[test]
    fn search_placeholder_reads_as_english_for_every_slot() {
        let phrasing: Vec<String> = RosterSlot::iter()
            .map(|slot| slot.search_placeholder())
            .collect();
        assert_eq!(
            phrasing,
            [
                "Search QBs",
                "Search RBs",
                "Search RBs",
                "Search WRs",
                "Search WRs",
                "Search WRs",
                "Search TEs",
                "Search players",
                "Search defenses",
            ]
        );
    }

    #[test]
    fn parse_slot_accepts_the_enum_strings_and_rejects_garbage() {
        assert_eq!(parse_slot("QB").unwrap(), RosterSlot::Qb);
        assert_eq!(parse_slot("RB2").unwrap(), RosterSlot::Rb2);
        assert_eq!(parse_slot("DEF").unwrap(), RosterSlot::Def);
        assert!(matches!(parse_slot("rb1"), Err(AppError::NotFound)));
        assert!(matches!(parse_slot("WRAP"), Err(AppError::NotFound)));
    }
}
