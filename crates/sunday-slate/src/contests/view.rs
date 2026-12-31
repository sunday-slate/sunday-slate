//! What the contest list and a contest's page show.

use nfl_data::{ScoreStatus, SlateScores};
use nfl_model::{Game, SeasonWeek};
use std::cmp::Reverse;
use std::collections::HashSet;

use nfl_data::slates::{Slate, SlateId, SlateStatus};
use time::OffsetDateTime;

use crate::contests::ranking::{ContestEntrant, winners};
use crate::entries::EntryId;
use crate::fantasy_teams::{self, FantasyTeamId, LeagueTeam};
use crate::format::{format_dates, format_kickoff, format_points, time_until};
use crate::live::{self, Coverage};
use crate::standings::standings::ScoredFantasyTeam;

pub fn listed_contests<'a>(
    contests: impl Iterator<Item = &'a Slate>,
    current_week: Option<SeasonWeek>,
    now: OffsetDateTime,
) -> Vec<Slate> {
    contests
        .filter(|slate| !slate.upcoming(now) || current_week == Some(slate.season_week))
        .cloned()
        .collect()
}

/// A contest's winning fantasy team, for display.
pub struct WinnerRow {
    pub name: String,
    pub owner_name: String,
    pub points: f64,
}

impl WinnerRow {
    pub fn points_str(&self) -> String {
        format_points(self.points)
    }
}

/// An upcoming contest's kickoff, as the middle column's headline and
/// sub-line: "Sunday" over "1:00pm ET".
pub struct Kickoff {
    pub weekday: String,
    pub time: String,
}

impl Kickoff {
    /// Rendered in US Eastern wall-clock time. Converting the instant keeps
    /// this correct for inputs with any stored offset.
    fn new(kickoff: OffsetDateTime) -> Self {
        use time::macros::format_description;
        let k = nfl_model::to_eastern(kickoff);
        let time = k
            .format(format_description!(
                "[hour repr:12 padding:none]:[minute][period case:lower]"
            ))
            .expect("kickoff carries a time");
        Self {
            weekday: k
                .format(format_description!("[weekday]"))
                .expect("kickoff carries a weekday"),
            time: format!("{time} ET"),
        }
    }
}

/// One rendered contest-list row.
pub struct ContestRow {
    /// The `/contests/{id}` link target.
    pub id: SlateId,
    pub name: String,
    pub dates: String,
    /// Upcoming rows only.
    pub kickoff: Option<Kickoff>,
    pub entry_count: usize,
    pub winners: Vec<WinnerRow>,
    pub state: SlateStatus,
    pub pending_official: bool,
}
impl ContestRow {
    pub fn is_finished(&self) -> bool {
        self.state == SlateStatus::Finished
    }
}

/// Fold contests and scored fantasy teams into display rows, newest first.
/// Winners show only once a contest has finished.
pub fn contest_list(
    contests: &[Slate],
    teams: &[ScoredFantasyTeam],
    now: OffsetDateTime,
) -> Vec<ContestRow> {
    let mut dated: Vec<(Option<OffsetDateTime>, ContestRow)> = contests
        .iter()
        .map(|slate| {
            let state = slate.status(now);
            let first = slate.kickoff.map(nfl_model::to_eastern);
            let dates = first.map_or_else(String::new, |first| {
                let day = first.date();
                let last = if slate.multiday {
                    day.next_day().unwrap_or(day)
                } else {
                    day
                };
                format_dates(day, last)
            });
            let row = ContestRow {
                id: slate.id,
                name: slate.name.clone(),
                dates,
                kickoff: match (state, first) {
                    (SlateStatus::Upcoming, Some(kickoff)) => Some(Kickoff::new(kickoff)),
                    _ => None,
                },
                entry_count: teams
                    .iter()
                    .filter(|t| t.entered.contains(&slate.id))
                    .count(),
                winners: match state {
                    SlateStatus::Finished => winners(slate.id, teams),
                    _ => Vec::new(),
                },
                state,
                pending_official: false,
            };
            (first, row)
        })
        .collect();

    // Newest first; contests with no resolvable kickoff sort last (stable).
    dated.sort_by_key(|(first, _)| Reverse(*first));
    dated.into_iter().map(|(_, row)| row).collect()
}

#[cfg(test)]
mod contest_list_tests {
    use super::*;
    use nfl_model::{Season, SeasonWeek, Week};
    use time::Date;
    use time::macros::{date, datetime};

    /// A fixed "now" late enough that every Sept 2025 contest is finished.
    fn now() -> OffsetDateTime {
        datetime!(2026 - 01 - 01 0:00 UTC)
    }

    /// A 1:00pm Eastern kickoff on `date`.
    fn kickoff(date: Date) -> OffsetDateTime {
        date.with_hms(13, 0, 0)
            .expect("valid time")
            .assume_offset(nfl_model::eastern_offset(date))
    }

    fn contest(id: i64, name: &str, kickoff: Option<OffsetDateTime>, multiday: bool) -> Slate {
        Slate {
            id: SlateId(id),
            season_week: SeasonWeek {
                season: Season(2026),
                week: Week(1),
            },
            name: name.into(),
            kickoff,
            multiday,
        }
    }

    fn team(name: &str, entered: &[i64], scores: &[(i64, f64)]) -> ScoredFantasyTeam {
        ScoredFantasyTeam {
            id: FantasyTeamId(0),
            name: name.into(),
            owner_name: "Owner".into(),
            logo: None,
            entered: entered.iter().map(|c| SlateId(*c)).collect(),
            scores: scores.iter().map(|(c, p)| (SlateId(*c), *p)).collect(),
        }
    }

    fn one_day(id: i64, name: &str, day: Date) -> Slate {
        contest(id, name, Some(kickoff(day)), false)
    }

    #[test]
    fn upcoming_contest_shows_kickoff_and_no_winner() {
        let rows = contest_list(
            &[one_day(1, "Week 2", date!(2025 - 09 - 14))],
            &[team("Alpha", &[1], &[(1, 13.0)])],
            datetime!(2025 - 09 - 10 12:00 UTC),
        );
        assert_eq!(rows[0].state, SlateStatus::Upcoming);
        assert!(rows[0].winners.is_empty(), "upcoming shows no winner");
        let kickoff = rows[0].kickoff.as_ref().expect("kickoff shown");
        assert_eq!(kickoff.weekday, "Sunday");
        assert_eq!(kickoff.time, "1:00pm ET");
    }

    #[test]
    fn stored_utc_kickoff_displays_in_eastern() {
        // Sunday Nov 8, 8 PM EST; a UTC-date read would say Monday Nov 9.
        let rows = contest_list(
            &[contest(
                1,
                "Week 10",
                Some(datetime!(2026-11-09 01:00 UTC)),
                false,
            )],
            &[],
            datetime!(2026-11-05 12:00 UTC),
        );
        assert_eq!(rows[0].dates, "Nov 8");
        let kickoff = rows[0].kickoff.as_ref().expect("upcoming shows kickoff");
        assert_eq!(kickoff.weekday, "Sunday");
        assert_eq!(kickoff.time, "8:00pm ET");
    }

    #[test]
    fn live_contest_has_no_winner() {
        let rows = contest_list(
            &[one_day(1, "Week 2", date!(2025 - 09 - 14))],
            &[team("Alpha", &[1], &[(1, 13.0)])],
            datetime!(2025 - 09 - 14 20:00 UTC),
        );
        assert_eq!(rows[0].state, SlateStatus::Live);
        assert!(rows[0].winners.is_empty(), "live shows no winner");
        assert!(rows[0].kickoff.is_none());
    }

    #[test]
    fn a_contest_stays_live_until_its_last_gameday_is_over() {
        // A Sunday-to-Monday slate is live through late Monday Eastern.
        let list_at = |now| {
            contest_list(
                &[contest(
                    1,
                    "Week 2",
                    Some(datetime!(2025-09-14 17:00 UTC)),
                    true,
                )],
                &[team("Alpha", &[1], &[(1, 13.0)])],
                now,
            )
        };
        let monday = list_at(datetime!(2025-09-16 03:59:59 UTC));
        assert_eq!(monday[0].state, SlateStatus::Live);
        assert_eq!(monday[0].dates, "Sep 14–15");
        let tuesday = list_at(datetime!(2025-09-16 04:00 UTC));
        assert!(tuesday[0].is_finished());
        assert_eq!(tuesday[0].dates, "Sep 14–15");
    }

    #[test]
    fn finished_contest_shows_winner() {
        let rows = contest_list(
            &[one_day(1, "Week 1", date!(2025 - 09 - 07))],
            &[team("Alpha", &[1], &[(1, 13.0)])],
            datetime!(2025 - 09 - 09 12:00 UTC),
        );
        assert!(rows[0].is_finished());
        assert_eq!(rows[0].winners.len(), 1);
        assert_eq!(rows[0].winners[0].name, "Alpha");
    }

    #[test]
    fn winner_is_top_score_with_entry_count() {
        let rows = contest_list(
            &[one_day(1, "Week 1", date!(2025 - 09 - 07))],
            &[
                team("Alpha", &[1], &[(1, 13.0)]),
                team("Bravo", &[1], &[(1, 5.0)]),
            ],
            now(),
        );
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].name, "Week 1");
        assert_eq!(rows[0].entry_count, 2);
        assert_eq!(rows[0].winners.len(), 1);
        assert_eq!(rows[0].winners[0].name, "Alpha");
        assert_eq!(rows[0].winners[0].points, 13.0);
    }

    #[test]
    fn tied_top_scores_all_win() {
        let rows = contest_list(
            &[one_day(1, "Week 1", date!(2025 - 09 - 07))],
            &[
                team("Alpha", &[1], &[(1, 50.0)]),
                team("Bravo", &[1], &[(1, 50.0)]),
                team("Charlie", &[1], &[(1, 10.0)]),
            ],
            now(),
        );
        let names: Vec<&str> = rows[0].winners.iter().map(|w| w.name.as_str()).collect();
        assert_eq!(names, vec!["Alpha", "Bravo"]);
    }

    #[test]
    fn winners_survive_a_sub_cent_scoring_difference() {
        // Two identical lineups whose sums land a bit apart must both win.
        let rows = contest_list(
            &[one_day(1, "Week 1", date!(2025 - 09 - 07))],
            &[
                team("Alpha", &[1], &[(1, 50.0)]),
                team("Bravo", &[1], &[(1, 50.0 + 1e-12)]),
            ],
            now(),
        );
        let names: Vec<&str> = rows[0].winners.iter().map(|w| w.name.as_str()).collect();
        assert_eq!(names, vec!["Alpha", "Bravo"]);
    }

    #[test]
    fn zero_top_score_suppresses_winners() {
        let rows = contest_list(
            &[one_day(1, "Week 1", date!(2025 - 09 - 14))],
            &[
                team("Alpha", &[1], &[(1, 0.0)]),
                team("Bravo", &[1], &[(1, 0.0)]),
            ],
            now(),
        );
        assert!(rows[0].winners.is_empty(), "no 0-point winner");
        assert_eq!(rows[0].entry_count, 2);
    }

    #[test]
    fn contest_without_entries_is_schedule_only() {
        let rows = contest_list(
            &[one_day(1, "Week 2", date!(2025 - 09 - 14))],
            &[team("Alpha", &[], &[])],
            now(),
        );
        assert_eq!(rows[0].entry_count, 0);
        assert!(rows[0].winners.is_empty());
    }

    #[test]
    fn sorts_newest_first_undated_last() {
        let rows = contest_list(
            &[
                one_day(1, "Week 1", date!(2025 - 09 - 07)),
                one_day(2, "Week 2", date!(2025 - 09 - 14)),
                contest(3, "Mystery", None, false),
            ],
            &[],
            now(),
        );
        let names: Vec<&str> = rows.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, vec!["Week 2", "Week 1", "Mystery"]);
    }

    #[test]
    fn lists_started_contests_and_all_current_week_slates() {
        let at = datetime!(2025 - 09 - 10 18:00 UTC);
        let past = one_day(1, "Week 1", date!(2025 - 09 - 07));
        let live = one_day(2, "Live", date!(2025 - 09 - 10));
        let current_week = SeasonWeek {
            week: Week(2),
            ..past.season_week
        };
        let holiday = Slate {
            season_week: current_week,
            ..one_day(3, "Holiday", date!(2025 - 09 - 11))
        };
        let main = Slate {
            season_week: current_week,
            ..one_day(4, "Week 2", date!(2025 - 09 - 14))
        };
        let other = one_day(5, "Other week", date!(2025 - 09 - 21));
        let contests = [past, live, holiday, main, other];

        let listed = listed_contests(contests.iter(), Some(current_week), at);
        assert_eq!(
            listed.iter().map(|c| c.id).collect::<Vec<_>>(),
            vec![SlateId(1), SlateId(2), SlateId(3), SlateId(4)]
        );
    }

    #[test]
    fn date_display_single_day_and_ranges() {
        let rows = contest_list(
            &[
                one_day(1, "Single", date!(2025 - 09 - 07)),
                contest(2, "SameMonth", Some(datetime!(2026-01-10 17:00 UTC)), true),
                contest(3, "CrossMonth", Some(datetime!(2025-11-30 17:00 UTC)), true),
                contest(4, "NoDate", None, false),
            ],
            &[],
            now(),
        );
        let by_name = |n: &str| rows.iter().find(|r| r.name == n).unwrap();
        assert_eq!(by_name("Single").dates, "Sep 7");
        assert_eq!(by_name("SameMonth").dates, "Jan 10–11");
        assert_eq!(by_name("CrossMonth").dates, "Nov 30 – Dec 1");
        assert_eq!(by_name("NoDate").dates, "");
    }

    #[test]
    fn winner_row_formatting() {
        let w = WinnerRow {
            name: "Gridiron Giants".into(),
            owner_name: "Mike".into(),
            points: 142.5,
        };
        assert_eq!(w.points_str(), "142.50");
    }
}

/// A rendered contest entry row. Pre-results, `rank` and `points` are `None`
/// and `winner` is false on every row.
pub struct EntryRow {
    /// The `/entries/{id}` link target.
    pub id: EntryId,
    pub rank: Option<u32>,
    pub name: String,
    pub owner_name: String,
    pub logo: Option<String>,
    pub points: Option<f64>,
    pub coverage: Coverage,
    pub winner: bool,
    /// The viewer's own entry, highlighted in every contest state; pinned first
    /// and linked while the slate is open.
    pub mine: bool,
    /// The entry's live projection, only on the Provisional path.
    pub projected: Option<f64>,
    /// The entry's original pregame projection, only on the Provisional path.
    pub original_projected: Option<f64>,
}

impl EntryRow {
    /// An entrant as an unranked, unscored row — the shared base for both
    /// list states.
    pub(super) fn unscored(e: ContestEntrant) -> EntryRow {
        EntryRow {
            id: e.id,
            rank: None,
            name: e.name,
            owner_name: e.owner_name,
            logo: e.logo,
            points: None,
            coverage: Coverage::Unavailable,
            winner: false,
            mine: false,
            projected: None,
            original_projected: None,
        }
    }

    /// Up to two initials from the fantasy team name, for the logo fallback.
    pub fn monogram(&self) -> String {
        fantasy_teams::monogram(&self.name)
    }

    /// The points as `"1,247.50"`, or `None` pre-results.
    pub fn points_str(&self) -> Option<String> {
        self.points.map(format_points)
    }

    /// The live projection as `"152.10"`, or `None` off the live path.
    pub fn projected_str(&self) -> Option<String> {
        self.projected.map(format_points)
    }

    pub fn projected_tone(&self) -> &'static str {
        live::projection_tone(self.projected, self.original_projected)
    }
}

pub(super) fn mark_my_entry(rows: &mut [EntryRow], mine: Option<EntryId>) -> Option<usize> {
    let mine = mine?;
    rows.iter_mut().enumerate().find_map(|(index, row)| {
        (row.id == mine).then(|| {
            row.mine = true;
            index
        })
    })
}

/// Entrants as rows in the order given (entry order), never scored: the
/// pre-kickoff roll call. The viewer's own entry, when given, is pinned first
/// and marked `mine`, so the page leads with "you're in".
pub(super) fn rows_in_entry_order(
    entrants: Vec<ContestEntrant>,
    mine: Option<EntryId>,
) -> Vec<EntryRow> {
    let mut rows: Vec<EntryRow> = entrants.into_iter().map(EntryRow::unscored).collect();
    if let Some(i) = mark_my_entry(&mut rows, mine)
        && i > 0
    {
        let row = rows.remove(i);
        rows.insert(0, row);
    }
    rows
}

/// A slate game for display: its matchup and Eastern kickoff.
pub struct GameRow {
    pub matchup: String,
    pub kickoff: Option<String>,
}

/// Display rows for a slate, chronological; games with no kickoff sort last.
pub fn game_rows(games: &[Game]) -> Vec<GameRow> {
    let mut rows: Vec<(Option<OffsetDateTime>, GameRow)> = games
        .iter()
        .map(|g| {
            let et = g.kickoff_eastern();
            (
                et,
                GameRow {
                    matchup: format!("{} @ {}", g.away_team.as_str(), g.home_team.as_str()),
                    kickoff: et.map(format_kickoff),
                },
            )
        })
        .collect();
    // `is_none()` first puts kickoff-less games last; `Option` orders `None`
    // before `Some`.
    rows.sort_by(|a, b| {
        (a.0.is_none(), a.0, &a.1.matchup).cmp(&(b.0.is_none(), b.0, &b.1.matchup))
    });
    rows.into_iter().map(|(_, r)| r).collect()
}

/// A league team with no entry in an upcoming contest: the "still to enter"
/// roll call under the entered list.
pub struct WaitingRow {
    pub name: String,
    pub owner_name: String,
    pub logo: Option<String>,
    /// The viewer's own team, pinned first, highlighted, and linked to the
    /// lineup editor.
    pub mine: bool,
}

impl WaitingRow {
    /// Up to two initials from the fantasy team name, for the logo fallback.
    pub fn monogram(&self) -> String {
        fantasy_teams::monogram(&self.name)
    }
}

/// The league's teams with no entry in this contest, in the store's name
/// order. The viewer's own team, when it is one of them, is pinned first and
/// marked `mine`, so the page leads with "you're not in yet".
pub(super) fn waiting_rows(
    teams: Vec<LeagueTeam>,
    entered: &HashSet<FantasyTeamId>,
    viewer: Option<FantasyTeamId>,
) -> Vec<WaitingRow> {
    let mut rows: Vec<WaitingRow> = teams
        .into_iter()
        .filter(|t| !entered.contains(&t.id))
        .map(|t| WaitingRow {
            name: t.name,
            owner_name: t.owner_name,
            logo: t.logo.as_ref().map(|m| m.url()),
            mine: Some(t.id) == viewer,
        })
        .collect();
    if let Some(i) = rows.iter().position(|r| r.mine)
        && i > 0
    {
        let row = rows.remove(i);
        rows.insert(0, row);
    }
    rows
}

/// The pre-kickoff header: entries stay open until the slate's first kickoff,
/// so the page leads with when that is and how long is left.
pub struct Upcoming {
    /// `"Sun, Nov 23 · 1:00 PM ET"`.
    pub kickoff: String,
    /// `"in 1 hour"` — how long until entries lock.
    pub countdown: String,
}

impl Upcoming {
    /// `None` once `contest` has kicked off, and while its kickoff is unknown.
    pub(super) fn new(contest: &Slate, now: OffsetDateTime) -> Option<Self> {
        let kickoff = contest.kickoff.filter(|_| contest.upcoming(now))?;
        Some(Self {
            kickoff: format!("{} ET", format_kickoff(nfl_model::to_eastern(kickoff))),
            countdown: time_until(now, kickoff),
        })
    }
}

/// Everything the contest details page shows.
pub struct ContestDetails {
    pub name: String,
    /// The slate, shown only before its first kickoff. Once the games are
    /// under way the entry rows carry the contest.
    pub games: Vec<GameRow>,
    pub rows: Vec<EntryRow>,
    /// League teams with no entry yet, empty outside the pre-kickoff window.
    pub waiting: Vec<WaitingRow>,
    /// The pre-kickoff header. `Some` exactly while the slate is upcoming —
    /// the same window in which `games` is non-empty.
    pub upcoming: Option<Upcoming>,
    /// The viewer's committed entry, when their team entered this contest.
    pub my_entry: Option<EntryId>,
    /// Whether lineups may still be entered: the slate has games and has not
    /// kicked off.
    pub entries_open: bool,
    pub score: ContestScoreMeta,
}

#[derive(Default)]
pub struct ContestScoreMeta {
    pub coverage: Coverage,
    pub events_url: Option<String>,
    pub active: bool,
    pub delayed: bool,
    pub official: bool,
}

pub(super) fn contest_score_meta(
    scores: SlateScores,
    rows: &[Coverage],
    events_url: Option<String>,
) -> ContestScoreMeta {
    let coverage = match scores.status {
        ScoreStatus::Official => Coverage::Complete,
        ScoreStatus::Live => {
            let has_partial = rows.contains(&Coverage::Partial);
            let has_unavailable = rows.contains(&Coverage::Unavailable);
            let has_usable = rows.iter().any(|row| *row != Coverage::Unavailable);
            if has_partial || (has_unavailable && has_usable) {
                Coverage::Partial
            } else if !rows.is_empty() && !has_usable {
                Coverage::Unavailable
            } else {
                Coverage::Complete
            }
        }
        ScoreStatus::Upcoming | ScoreStatus::Unavailable => Coverage::Unavailable,
    };
    ContestScoreMeta {
        coverage,
        events_url,
        active: scores.active,
        delayed: scores.delayed,
        official: scores.status == ScoreStatus::Official,
    }
}

#[cfg(test)]
pub(super) mod tests {

    use super::*;
    use nfl_model::{Game, Season, Week};
    use time::OffsetDateTime;
    use time::macros::datetime;

    pub(in crate::contests) fn game(
        id: &str,
        away: &str,
        home: &str,
        kickoff: Option<OffsetDateTime>,
    ) -> Game {
        Game {
            game_id: id.into(),
            season_week: SeasonWeek {
                season: Season(2025),
                week: Week(19),
            },
            kickoff,
            away_team: away.parse().unwrap(),
            home_team: home.parse().unwrap(),
            home_score: None,
            away_score: None,
        }
    }
    #[test]
    fn live_entry_row_colors_projection_against_original_projection() {
        let mut row = EntryRow {
            id: EntryId(1),
            rank: Some(1),
            name: "Gridiron Giants".into(),
            owner_name: "Mike".into(),
            logo: None,
            points: Some(20.0),
            coverage: Coverage::Complete,
            winner: false,
            mine: false,
            projected: Some(25.0),
            original_projected: Some(22.0),
        };
        assert_eq!(row.projected_str().as_deref(), Some("25.00"));
        assert_eq!(row.projected_tone(), "over");

        row.projected = Some(19.0);
        assert_eq!(row.projected_tone(), "under");

        row.projected = Some(22.0);
        assert_eq!(row.projected_tone(), "");

        row.original_projected = None;
        assert_eq!(row.projected_tone(), "");
    }

    #[test]
    fn game_rows_are_chronological_with_eastern_kickoffs() {
        let rows = game_rows(&[
            game("b", "BUF", "JAX", Some(datetime!(2026-01-11 18:00 UTC))),
            game("a", "LA", "CAR", Some(datetime!(2026-01-10 21:30 UTC))),
            game("c", "SF", "PHI", None),
        ]);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].matchup, "LA @ CAR");
        assert_eq!(rows[0].kickoff.as_deref(), Some("Sat, Jan 10 · 4:30 PM"));
        assert_eq!(rows[1].matchup, "BUF @ JAX");
        assert_eq!(rows[1].kickoff.as_deref(), Some("Sun, Jan 11 · 1:00 PM"));
        assert_eq!(rows[2].matchup, "SF @ PHI", "kickoff-less games sort last");
        assert_eq!(rows[2].kickoff, None);
    }

    pub(in crate::contests) const KICKOFF: OffsetDateTime = datetime!(2026 - 09 - 13 17:00 UTC);

    #[test]
    fn upcoming_header_shows_the_eastern_kickoff_and_counts_down_to_it() {
        let contest = Slate {
            id: SlateId(20260011),
            season_week: SeasonWeek {
                season: Season(2026),
                week: Week(1),
            },
            name: "Week 1".into(),
            kickoff: Some(KICKOFF),
            multiday: false,
        };
        let header = Upcoming::new(&contest, datetime!(2026-09-10 12:00 UTC)).expect("upcoming");
        assert_eq!(header.kickoff, "Sun, Sep 13 · 1:00 PM ET");
        assert_eq!(header.countdown, "in 3 days");
        assert!(
            Upcoming::new(&contest, KICKOFF).is_none(),
            "gone at kickoff"
        );
    }
}
