//! The updates a feed must keep so a rebuilt reducer reaches the same state
//! without another request.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use nfl_model::LiveSlate;

use super::LiveUpdate;

#[derive(Clone)]
struct Retained {
    sequence: u64,
    update: Arc<LiveUpdate>,
}

#[derive(Clone, Default)]
struct GameReplay {
    latest_player_section: Option<Retained>,
    latest_home_defense: Option<Retained>,
    latest_away_defense: Option<Retained>,
    latest: Option<Retained>,
}

/// One feed's retained updates: the latest of each kind that changes reducer
/// state, so replaying them in sequence order rebuilds that state.
#[derive(Clone)]
pub(crate) struct FeedReplay {
    pub(crate) slate: LiveSlate,
    latest_failure: Option<Retained>,
    games: HashMap<String, GameReplay>,
    ingested: u64,
}

impl FeedReplay {
    pub(crate) fn new(slate: LiveSlate) -> Self {
        Self {
            slate,
            latest_failure: None,
            games: HashMap::new(),
            ingested: 0,
        }
    }

    pub(crate) fn ingest(&mut self, update: Arc<LiveUpdate>) {
        self.ingested += 1;
        let retained = Some(Retained {
            sequence: self.ingested,
            update: Arc::clone(&update),
        });
        match update.as_ref() {
            LiveUpdate::Failed => self.latest_failure = retained,
            LiveUpdate::Game(snapshot) => {
                let game = &snapshot.game;
                let replay = self.games.entry(game.game_id.clone()).or_default();
                if snapshot.players.is_some() {
                    replay.latest_player_section = retained.clone();
                }
                let reported = |team| {
                    snapshot
                        .defenses
                        .iter()
                        .flatten()
                        .any(|defense| defense.team == team)
                };
                if reported(game.home_team) {
                    replay.latest_home_defense = retained.clone();
                }
                if reported(game.away_team) {
                    replay.latest_away_defense = retained.clone();
                }
                replay.latest = retained;
            }
        }
    }

    pub(crate) fn updates(&self) -> impl Iterator<Item = Arc<LiveUpdate>> {
        let games = self.games.values().flat_map(|replay| {
            [
                &replay.latest_player_section,
                &replay.latest_home_defense,
                &replay.latest_away_defense,
                &replay.latest,
            ]
        });
        games
            .chain([&self.latest_failure])
            .flatten()
            .map(|retained| (retained.sequence, Arc::clone(&retained.update)))
            .collect::<BTreeMap<_, _>>()
            .into_values()
    }
}
