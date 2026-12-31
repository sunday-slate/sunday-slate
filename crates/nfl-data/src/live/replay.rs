//! The poll events a feed must keep so a rebuilt reducer reaches the same
//! state without asking the provider again.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use tank01_data::{PollEvent, ProviderOutcome};

use nfl_model::{LiveGame, LiveSlate};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FeedTerminal {
    Running,
    Completed,
    Failed,
}

#[derive(Clone, Default)]
struct BoxReplay {
    latest_player_section: Option<Arc<PollEvent>>,
    latest_home_defense: Option<Arc<PollEvent>>,
    latest_away_defense: Option<Arc<PollEvent>>,
    latest_success: Option<Arc<PollEvent>>,
    latest_response: Option<Arc<PollEvent>>,
    latest_failure: Option<Arc<PollEvent>>,
}

/// One feed's retained events: the latest event of each kind that changes
/// reducer state, so replaying them in sequence order rebuilds that state.
#[derive(Clone)]
pub(crate) struct FeedReplay {
    pub(crate) slate: LiveSlate,
    scoreboard_success: Option<Arc<PollEvent>>,
    scoreboard_response: Option<Arc<PollEvent>>,
    boxes: HashMap<String, BoxReplay>,
    terminal: FeedTerminal,
}

impl FeedReplay {
    pub(crate) fn new(slate: LiveSlate) -> Self {
        Self {
            slate,
            scoreboard_success: None,
            scoreboard_response: None,
            boxes: HashMap::new(),
            terminal: FeedTerminal::Running,
        }
    }

    fn accepts_box(&self, game: &LiveGame) -> bool {
        self.slate.games.iter().any(|candidate| {
            candidate.game_id == game.game_id && candidate.tank01_game_id == game.tank01_game_id
        })
    }

    pub(crate) fn ingest(&mut self, event: Arc<PollEvent>) {
        match event.as_ref() {
            PollEvent::Scoreboard { response, .. } => {
                replace_latest(&mut self.scoreboard_response, &event);
                if matches!(&response.outcome, ProviderOutcome::Value(_)) {
                    replace_latest(&mut self.scoreboard_success, &event);
                }
            }
            PollEvent::BoxScore { game, response, .. } if self.accepts_box(game) => {
                let replay = self.boxes.entry(game.game_id.clone()).or_default();
                replace_latest(&mut replay.latest_response, &event);
                if let ProviderOutcome::Value(snapshot) = &response.outcome {
                    replace_latest(&mut replay.latest_success, &event);
                    if snapshot.players.is_some() {
                        replace_latest(&mut replay.latest_player_section, &event);
                    }
                    if let Some(defenses) = &snapshot.defenses {
                        let reported = |team| {
                            defenses.iter().any(|defense| {
                                defense.team == team
                                    && defense.dst_present
                                    && defense.team_stats_present
                            })
                        };
                        if reported(game.home_team) {
                            replace_latest(&mut replay.latest_home_defense, &event);
                        }
                        if reported(game.away_team) {
                            replace_latest(&mut replay.latest_away_defense, &event);
                        }
                    }
                } else {
                    replace_latest(&mut replay.latest_failure, &event);
                }
            }
            PollEvent::RunFinished { .. } => {
                self.terminal = FeedTerminal::Completed;
            }
            PollEvent::BoxScore { .. } => {}
        }
    }

    pub(crate) fn events(&self) -> Vec<Arc<PollEvent>> {
        let mut events = BTreeMap::<u64, Arc<PollEvent>>::new();
        let boxes = self.boxes.values().flat_map(|replay| {
            [
                replay.latest_player_section.as_ref(),
                replay.latest_home_defense.as_ref(),
                replay.latest_away_defense.as_ref(),
                replay.latest_success.as_ref(),
                replay.latest_response.as_ref(),
                replay.latest_failure.as_ref(),
            ]
        });
        for event in [
            self.scoreboard_success.as_ref(),
            self.scoreboard_response.as_ref(),
        ]
        .into_iter()
        .chain(boxes)
        .flatten()
        {
            events.insert(event_sequence(event), Arc::clone(event));
        }
        events.into_values().collect()
    }

    pub(crate) fn fail(&mut self) {
        if self.terminal == FeedTerminal::Running {
            self.terminal = FeedTerminal::Failed;
        }
    }

    pub(crate) fn is_failed(&self) -> bool {
        self.terminal == FeedTerminal::Failed
    }
}

fn replace_latest(slot: &mut Option<Arc<PollEvent>>, event: &Arc<PollEvent>) {
    if slot
        .as_ref()
        .is_none_or(|current| event_sequence(current) < event_sequence(event))
    {
        *slot = Some(Arc::clone(event));
    }
}

fn event_sequence(event: &PollEvent) -> u64 {
    match event {
        PollEvent::Scoreboard { sequence, .. }
        | PollEvent::BoxScore { sequence, .. }
        | PollEvent::RunFinished { sequence, .. } => *sequence,
    }
}
