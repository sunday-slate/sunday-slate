//! The owner's lineup before kickoff.

use nfl_data::salaried_players::SalariedPlayer;
use nfl_data::slates::SlateId;
use nfl_model::{NflPlayerId, PlayerOrDefenseId, TeamAbbr};

use crate::avatars::Avatars;
use crate::entries::lineup_view::{PickInfo, SALARY_CAP};
use crate::entries::{Lineup, RosterSlot};
use crate::fantasy_teams;
use crate::format::format_thousands;
use crate::live::PregameProjection;

/// The owner's pre-kickoff lineup review: the scored page's skeleton carrying
/// what matters before play — salaries and the slate schedule.
pub struct EntryPreview {
    pub team_name: String,
    pub owner_name: String,
    pub logo_url: Option<String>,
    pub contest_id: SlateId,
    /// Names the page: "Week 12 Lineup".
    pub contest_name: String,
    pub rows: Vec<PreviewRow>,
    pub(super) spent: i64,
}

impl EntryPreview {
    /// Up to two initials from the fantasy team name, for the logo fallback.
    pub fn monogram(&self) -> String {
        fantasy_teams::monogram(&self.team_name)
    }

    /// What the lineup left under the cap, `"$600"`.
    pub fn remaining_str(&self) -> String {
        format!("${}", format_thousands(SALARY_CAP - self.spent))
    }

    pub fn projection(&self) -> Option<PregameProjection> {
        picks_projection(self.rows.iter().map(|row| row.info.as_ref()))
    }
}

/// The picks' displayed projections summed over those that have one, so the
/// total adds up to the rows; a pick with no priced row counts as unprojected.
pub fn picks_projection<'a>(
    picks: impl IntoIterator<Item = Option<&'a PickInfo>>,
) -> Option<PregameProjection> {
    PregameProjection::sum(
        picks
            .into_iter()
            .map(|pick| pick.and_then(PickInfo::displayed_projection)),
    )
}

/// One preview row: the slot and who fills it, `None` when the slate has no
/// priced row for the pick.
pub struct PreviewRow {
    pub slot: &'static str,
    pub info: Option<PickInfo>,
}

/// Preview rows in roster order, plus the total salary spent. Game scores are
/// stripped: nothing has been played from this entry's point of view.
pub fn build_preview(
    lineup: &Lineup,
    player: impl Fn(&NflPlayerId) -> Option<SalariedPlayer>,
    defense: impl Fn(&TeamAbbr) -> Option<SalariedPlayer>,
    avatars: &Avatars,
) -> (Vec<PreviewRow>, i64) {
    let mut rows: Vec<PreviewRow> = lineup
        .player_slots()
        .into_iter()
        .map(|(slot, id)| PreviewRow {
            slot: slot.position_label(),
            info: player(id).map(|salaried| {
                PickInfo::new(
                    salaried,
                    avatars.get(&PlayerOrDefenseId::Player(id.clone())),
                )
            }),
        })
        .collect();

    rows.push(PreviewRow {
        slot: RosterSlot::Def.position_label(),
        info: defense(&lineup.def).map(|salaried| {
            PickInfo::new(
                salaried,
                avatars.get(&PlayerOrDefenseId::Defense(lineup.def)),
            )
        }),
    });

    let spent = rows
        .iter()
        .filter_map(|row| row.info.as_ref())
        .map(PickInfo::salary)
        .sum();
    (rows, spent)
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;
    use crate::entries::lineup_view::tests::{lineup, salaried};
    use nfl_model::DfsPosition;

    #[test]
    fn preview_rows_carry_salary_and_schedule_never_scores() {
        let players: HashMap<NflPlayerId, SalariedPlayer> = lineup()
            .player_slots()
            .into_iter()
            .map(|(_, id)| {
                let (fppg, games) = if id.as_ref() == "00-RB1" {
                    (11.0, 2)
                } else {
                    (0.0, 0)
                };
                (
                    id.clone(),
                    salaried(
                        Some(id.as_ref()),
                        id.as_ref(),
                        DfsPosition::Rb,
                        5_000,
                        fppg,
                        games,
                    ),
                )
            })
            .collect();
        let defense = salaried(None, "KC DST", DfsPosition::Dst, 3_000, 6.5, 2);
        let (rows, spent) = build_preview(
            &lineup(),
            |id| players.get(id).cloned(),
            |team| (*team == TeamAbbr::KC).then(|| defense.clone()),
            &Avatars::default(),
        );
        assert_eq!(rows.len(), 9, "all nine slots");
        assert_eq!(
            spent,
            rows.iter()
                .filter_map(|r| r.info.as_ref())
                .map(PickInfo::salary)
                .sum::<i64>(),
            "spent is the sum of known salaries"
        );
        for row in &rows {
            let g = row.info.as_ref().expect("priced row").game();
            assert_eq!(g.away_score, None, "no game scores before kickoff");
            assert_eq!(g.home_score, None);
        }
        // Season pace flows to both position groups.
        let rb1 = rows
            .iter()
            .find(|r| r.slot == RosterSlot::Rb1.position_label())
            .expect("RB1 row")
            .info
            .as_ref()
            .expect("priced row");
        assert_eq!(rb1.fppg_str(), "11.0");
        assert_eq!(rb1.played_str(), "2");
        let def = &rows[8];
        assert_eq!(def.slot, RosterSlot::Def.position_label());
        let def = def.info.as_ref().expect("priced row");
        assert_eq!(def.fppg_str(), "6.5");
        assert_eq!(def.played_str(), "2");
    }
}
