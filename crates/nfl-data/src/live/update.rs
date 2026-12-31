use nfl_model::LiveGameSnapshot;

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum LiveUpdate {
    Game(Box<LiveGameSnapshot>),
    /// The request for all of a feed's games failed.
    Failed,
}
