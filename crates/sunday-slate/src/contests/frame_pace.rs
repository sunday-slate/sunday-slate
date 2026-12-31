//! When a live stream may send its next frame.

use std::time::Duration;

use tokio::sync::watch;
use tokio::time::Instant;

/// A slate's games each publish on their own poll, and the player list is
/// hundreds of rows, so it sends at most one frame per poll interval.
pub const PLAYER_LIST_SPACING: Duration = Duration::from_secs(20);

/// Waits for new revisions, and for `spacing` to pass since the last frame.
pub struct FramePace {
    revisions: watch::Receiver<u64>,
    spacing: Duration,
    next_frame_at: Instant,
}

impl FramePace {
    pub fn new(revisions: watch::Receiver<u64>, spacing: Duration) -> Self {
        Self {
            revisions,
            spacing,
            next_frame_at: Instant::now(),
        }
    }

    pub fn frame_sent(&mut self) {
        self.next_frame_at = Instant::now() + self.spacing;
    }

    /// Wait until a revision is due a frame. `None` once no more can come.
    pub async fn next_revision(&mut self) -> Option<()> {
        self.revisions.changed().await.ok()?;
        tokio::time::sleep_until(self.next_frame_at).await;
        // Revisions that arrived during the wait share this frame.
        self.revisions.mark_unchanged();
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn player_list_frames_are_20_seconds_apart_and_a_late_one_has_the_newest_scores() {
        let (scores, revisions) = watch::channel(0);
        let mut pace = FramePace::new(revisions, PLAYER_LIST_SPACING);
        pace.frame_sent();

        for (first, newest) in [(1, 2), (3, 4)] {
            let last_frame = Instant::now();
            scores.send_replace(first);
            let newer_scores = async {
                tokio::time::sleep(Duration::from_secs(10)).await;
                scores.send_replace(newest);
            };
            let shown = async {
                pace.next_revision().await;
                *scores.borrow()
            };

            let ((), shown) = tokio::join!(newer_scores, shown);

            assert_eq!(last_frame.elapsed(), Duration::from_secs(20));
            assert_eq!(shown, newest);
            pace.frame_sent();
        }
        let again = tokio::time::timeout(Duration::from_secs(60), pace.next_revision()).await;
        assert!(again.is_err(), "the newest scores already had their frame");
    }
}
