use std::collections::HashMap;

use nfl_model::{NflPlayerId, PlayerOrDefenseId, TeamAbbr};

use crate::entries::Lineup;

/// `"12.5%"`.
pub fn share_str(share: f64) -> String {
    format!("{:.1}%", share * 100.0)
}

/// Roster ownership across a contest's lineups: the fraction of lineups that
/// include each player and each team defense.
#[derive(Default)]
pub struct Ownership {
    shares: HashMap<PlayerOrDefenseId, f64>,
}

impl Ownership {
    pub fn pick(&self, id: &PlayerOrDefenseId) -> Option<f64> {
        self.shares.get(id).copied()
    }
    pub fn player(&self, id: &NflPlayerId) -> Option<f64> {
        self.shares
            .get(&PlayerOrDefenseId::Player(id.clone()))
            .copied()
    }
    pub fn defense(&self, team: &TeamAbbr) -> Option<f64> {
        self.shares.get(&PlayerOrDefenseId::Defense(*team)).copied()
    }
}

/// Count each pick across all lineups and divide by the lineup count.
pub fn compute_ownership<'a>(lineups: impl IntoIterator<Item = &'a Lineup>) -> Ownership {
    let mut total = 0.0;
    let mut counts: HashMap<PlayerOrDefenseId, u32> = HashMap::new();
    for lineup in lineups {
        total += 1.0;
        for id in lineup.player_ids() {
            *counts
                .entry(PlayerOrDefenseId::Player(id.clone()))
                .or_insert(0) += 1;
        }
        *counts
            .entry(PlayerOrDefenseId::Defense(lineup.def))
            .or_insert(0) += 1;
    }
    let frac = |c: u32| c as f64 / total;
    Ownership {
        shares: counts
            .into_iter()
            .map(|(value, count)| (value, frac(count)))
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entries::lineup_view::tests::lineup;

    #[test]
    fn ownership_is_the_share_of_lineups_rostering_a_pick() {
        let a = lineup(); // rb1 = 00-RB1, def = KC
        let mut b = lineup();
        b.rb1 = NflPlayerId("00-OTHER".into());
        b.def = TeamAbbr::SF;
        let own = compute_ownership(&[a.clone(), b]);
        // 00-QB is in both lineups -> 1.0; 00-RB1 in one of two -> 0.5.
        assert_eq!(own.player(&NflPlayerId("00-QB".into())), Some(1.0));
        assert_eq!(own.player(&NflPlayerId("00-RB1".into())), Some(0.5));
        // KC defense in one of two -> 0.5; a team nobody has -> None.
        assert_eq!(own.defense(&TeamAbbr::KC), Some(0.5));
        assert_eq!(own.defense(&TeamAbbr::DEN), None);
    }
}
