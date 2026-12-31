use nfl_model::{Game, Season, SeasonWeek, TeamAbbr, Week, eastern_offset, to_eastern};
use time::macros::date;
use time::{Date, OffsetDateTime, Time};

/// A two-day contest that is being played right now, at any time of any day.
///
/// The server only scores a contest live between its first kickoff and 12 hours after its
/// last one. It puts weekend games in a contest and keeps them there once that week has
/// begun, wherever they move. So publish `scheduled`, a past weekend, and then `current`.
pub struct LiveWeek {
    pub season_week: SeasonWeek,
    pub scheduled: [Game; 2],
    /// BUF at KC kicked off at the latest 1 PM Eastern, and GB at DET follows a day after it.
    /// No kickoff is near midnight or a clock change.
    pub current: [Game; 2],
}

impl LiveWeek {
    /// A playoff week.
    pub fn new(season: Season) -> Self {
        Self::in_week(
            season,
            Week(19),
            [date!(2026 - 01 - 11), date!(2026 - 01 - 10)],
        )
    }

    pub fn regular_season(season: Season) -> Self {
        Self::in_week(season, Week(18), [date!(2026 - 01 - 04); 2])
    }

    fn in_week(season: Season, week: Week, scheduled: [Date; 2]) -> Self {
        let now = to_eastern(OffsetDateTime::now_utc());
        let season_week = SeasonWeek { season, week };
        let games = |buf_at_kc: Date, gb_at_det: Date| {
            [
                game(season_week, TeamAbbr::BUF, TeamAbbr::KC, buf_at_kc),
                game(season_week, TeamAbbr::GB, TeamAbbr::DET, gb_at_det),
            ]
        };
        let kicked_off = if now.hour() < 13 {
            now.date() - time::Duration::DAY
        } else {
            now.date()
        };
        Self {
            season_week,
            scheduled: games(scheduled[0], scheduled[1]),
            current: games(kicked_off, kicked_off + time::Duration::DAY),
        }
    }
}

/// `away` at `home` on `date` at 1 PM Eastern.
fn game(season_week: SeasonWeek, away: TeamAbbr, home: TeamAbbr, date: Date) -> Game {
    let one_pm = Time::from_hms(13, 0, 0).expect("a valid time");
    Game {
        game_id: format!(
            "{}_{:02}_{}_{}",
            season_week.season,
            season_week.week.0,
            away.as_str(),
            home.as_str()
        ),
        season_week,
        kickoff: Some(date.with_time(one_pm).assume_offset(eastern_offset(date))),
        home_team: home,
        away_team: away,
        home_score: None,
        away_score: None,
    }
}
