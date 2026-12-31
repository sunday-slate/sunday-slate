//! Compares the points that ESPN's and Sleeper's stats give for a finished game.

use std::collections::BTreeMap;

use nfl_model::LiveGameSnapshot;

use super::identity::{IdentityMatch, LiveIdentityIndex};
use super::reducer::adapt_player;
use crate::scoring;

pub(super) struct Difference {
    pub(super) name: String,
    pub(super) espn: f64,
    pub(super) sleeper: f64,
}

struct Score {
    id: String,
    name: String,
    points: f64,
}

/// A player whom only one source lists has zero points in the other.
pub(super) fn differences(
    identity: &LiveIdentityIndex,
    espn: &LiveGameSnapshot,
    sleeper: &LiveGameSnapshot,
) -> Vec<Difference> {
    let mut found = BTreeMap::new();
    for score in scores(identity, espn) {
        difference(&mut found, score.id, score.name).espn = score.points;
    }
    for score in scores(identity, sleeper) {
        difference(&mut found, score.id, score.name).sleeper = score.points;
    }
    found
        .into_values()
        .filter(|found| (found.espn - found.sleeper).abs() > 0.001)
        .collect()
}

fn difference(
    found: &mut BTreeMap<String, Difference>,
    id: String,
    name: String,
) -> &mut Difference {
    found.entry(id).or_insert(Difference {
        name,
        espn: 0.0,
        sleeper: 0.0,
    })
}

fn scores(identity: &LiveIdentityIndex, game: &LiveGameSnapshot) -> Vec<Score> {
    let players = game.players.iter().flatten().filter_map(|row| {
        let IdentityMatch::Matched(id) = identity.resolve_player(row) else {
            return None;
        };
        let stats = adapt_player(game, row, id.clone(), None);
        Some(Score {
            id: id.0,
            name: row.name.clone().unwrap_or_default(),
            points: scoring::score_player(&stats).total,
        })
    });
    let defenses = game.defenses.iter().flatten().map(|row| Score {
        id: row.team.to_string(),
        name: format!("{} defense", row.team),
        points: scoring::score_live_defense(row).total,
    });
    players.chain(defenses).collect()
}
