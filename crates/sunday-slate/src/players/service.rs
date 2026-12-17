//! The player page's data.

use std::collections::HashMap;

use nfl_data::salaried_players::SalariedPlayer;
use nfl_data::scoring::{MatchupRank, PositionRanks};
use nfl_data::slates::SlateId;
use nfl_data::snapshot::Snapshot;
use nfl_data::{
    Appearance, DfsPosition, Game, PickScore, PlayerInsights, PlayerNews, ScoreStatus, Season,
    TeamAbbr, Week, to_eastern,
};
use time::macros::format_description;
use time::{Date, OffsetDateTime};

use crate::draft_entry;
use crate::entries::service::{PickInfo, compute_ownership, share_str, silhouette_url};
use crate::entries::store as entries_store;
use crate::entries::{NflPlayerId, PlayerOrDefenseId, RosterSlot};
use crate::fantasy_teams::FantasyTeamId;
use crate::injuries::InjuryChip;
use crate::nfl_teams::colors;
use crate::players::chart::PointsChart;
use crate::players::game_log::{self, GameRow, LogSources, WeekPrice};
use crate::scoring::format_points;
use crate::{AppError, AppState, assets, avatars, live};

const RECENT_GAMES: usize = 4;
const NEWS_ITEMS: usize = 8;

pub struct PlayerPage {
    pub name: String,
    pub team_name: Option<&'static str>,
    pub position: Option<String>,
    pub color: &'static str,
    pub avatar_url: String,
    pub injury: Injury,
    pub slate_name: String,
    /// The player on this slate. `None` when the player is not on it.
    pub slate: Option<OnSlate>,
    pub latest: Option<LatestNote>,
    pub chart: Option<PointsChart>,
    pub season: u16,
    /// Newest first.
    pub games: Vec<GameRow>,
    pub news: Vec<PlayerNews>,
    pub draft: Option<DraftAction>,
}

impl PlayerPage {
    pub fn recent_games(&self) -> impl Iterator<Item = &GameRow> {
        self.games
            .iter()
            .filter(|game| !game.is_bye())
            .take(RECENT_GAMES)
    }
}

pub struct Injury {
    pub chip: Option<InjuryChip>,
    pub note: Option<String>,
    /// `"Dec 20"`.
    pub expected_back: Option<String>,
}

pub struct OnSlate {
    pub pick: PickInfo,
    /// `"vs Cincinnati Bengals"`.
    pub opponent: String,
    pub week: SlateWeek,
}

/// The pregame outlook until the slate's official stats are in, then the
/// week's result. Games in progress keep the outlook.
pub enum SlateWeek {
    Outlook(Outlook),
    Result(WeekResult),
}

pub struct Outlook {
    /// `"RB2"`.
    pub position_rank: Option<String>,
    pub matchup: Option<Matchup>,
    /// What the betting line implies the player's team will score.
    pub team_total: Option<TeamTotal>,
}

pub struct WeekResult {
    /// `"W 27–20"`.
    pub score: Option<String>,
    /// `"18.40"`; `None` when the player did not play.
    pub points: Option<String>,
    /// Whether the points beat (`"over"`) or missed (`"under"`) the pregame
    /// projection, or `""`.
    pub points_tone: &'static str,
    /// `"12.5%"` of the viewer's league lineups; `None` without any.
    pub drafted: Option<String>,
    /// `["24/33 passing, 286 yds, 2 TD"]`.
    pub stats: Vec<String>,
    /// `"76% of snaps"`.
    pub snaps: Option<String>,
}

pub struct Matchup {
    /// `"8th-fewest"`.
    pub rank: String,
    /// `"Bengals allow 14.2 a game to RBs"`.
    pub detail: String,
}

pub struct TeamTotal {
    pub team: &'static str,
    /// `"26.0"`.
    pub points: String,
}

/// RotoWire's latest headline, linking out for the analysis.
pub struct LatestNote {
    pub headline: String,
    pub date: Option<String>,
    pub link: Option<String>,
}

/// Adding to or removing from the slot whose picker opened the page.
pub struct DraftAction {
    pub action: String,
    pub value: String,
    pub is_picked: bool,
    pub over_cap: bool,
}

/// The page for `id` on the contest's slate; `league` is the viewer's, for
/// the drafted share. `NotFound` when the slate is unknown or no source knows
/// the player.
pub async fn player_page(
    state: &AppState,
    slate_id: SlateId,
    id: NflPlayerId,
    league: Option<i64>,
) -> Result<PlayerPage, AppError> {
    let snapshot = state.nfl.snapshot();
    let slate = snapshot.slate(&slate_id).ok_or(AppError::NotFound)?;
    let salaried = snapshot.player(&slate_id, &id).cloned();
    let season = slate.season_week.season;
    let now = state.now();
    let finished = snapshot.score_status(&slate_id, now) == ScoreStatus::Official;

    let avatar_ids = [PlayerOrDefenseId::Player(id.clone())];
    let (mut identities, avatars, stats, teams, games, ranks, insights, drafted) = tokio::try_join!(
        async { Ok::<_, AppError>(state.nfl.identify(std::slice::from_ref(&id)).await?) },
        avatars::by_id(&state.db, &avatar_ids),
        async { Ok(state.nfl.player_season_stats(&id, season).await?) },
        async { Ok(state.nfl.player_season_teams(&id, season).await?) },
        async { Ok(state.nfl.season_games(season).await?) },
        async {
            match salaried.as_ref().filter(|_| !finished) {
                Some(row) => Ok(state
                    .nfl
                    .position_ranks(
                        &id,
                        row.position,
                        row.game.opponent_of(row.team),
                        slate.season_week,
                    )
                    .await?),
                None => Ok(PositionRanks::default()),
            }
        },
        async {
            let upcoming = salaried
                .as_ref()
                .filter(|_| !finished)
                .map(|row| row.game.as_ref());
            Ok(state.nfl.player_insights(&id, season, upcoming).await?)
        },
        async {
            match league.filter(|_| finished && salaried.is_some()) {
                Some(league) => drafted_share(state, slate_id, league, &id).await,
                None => Ok(None),
            }
        },
    )?;

    // The slate row knows the team the player had that week; the identity
    // carries only the latest team.
    let (name, team, position) = match (identities.remove(&id), &salaried) {
        (identity, Some(row)) => (
            identity.map_or_else(|| row.name.clone(), |identity| identity.name),
            Some(row.team),
            Some(String::from(row.position)),
        ),
        (Some(identity), None) => (identity.name, identity.team, identity.position),
        (None, None) => return Err(AppError::NotFound),
    };

    let prices = season_prices(&snapshot, season, &id);
    let rows = game_log::rows(LogSources {
        season,
        stats: &stats,
        teams: &teams,
        games: &games,
        prices: &prices,
        insights: &insights,
    });
    let upcoming = salaried.as_ref().and_then(|row| {
        Some(game_log::UpcomingWeek {
            week: slate.season_week.week,
            projected: row.projected_points?,
        })
    });

    let media = avatars.into_values().next();
    let on_slate = salaried.map(|row| {
        let week = if finished {
            // The slate's official score, as the lineups show it.
            let score = snapshot.player_score(&slate_id, &id, now);
            let appearance = insights.appearance(&row.game);
            SlateWeek::Result(WeekResult::new(&row, score, appearance, drafted))
        } else {
            SlateWeek::Outlook(Outlook::new(&row, ranks, &insights))
        };
        OnSlate {
            opponent: versus(&row.game, row.team),
            pick: PickInfo::new(row, media.as_ref()),
            week,
        }
    });
    let avatar_url = match (&on_slate, &media) {
        (Some(on_slate), _) => on_slate.pick.avatar_url(),
        (None, Some(media)) => assets::versioned(&media.url()),
        (None, None) => silhouette_url(),
    };
    let latest = latest_note(&insights);

    Ok(PlayerPage {
        name,
        team_name: team.map(|team| team.full_name()),
        position,
        color: team.map_or("#374151", colors::background),
        avatar_url,
        injury: Injury {
            chip: on_slate
                .as_ref()
                .and_then(|on_slate| on_slate.pick.injury()),
            note: insights.injury_note.clone(),
            expected_back: insights.return_date.map(month_day),
        },
        slate_name: slate.name.clone(),
        slate: on_slate,
        latest,
        chart: PointsChart::new(&rows, upcoming),
        season: season.0,
        games: rows,
        news: insights.news.into_iter().take(NEWS_ITEMS).collect(),
        draft: None,
    })
}

/// The add or remove button for `slot`; `None` when the player cannot go there
/// or the slate has locked.
pub async fn draft_action(
    state: &AppState,
    team: FantasyTeamId,
    slate_id: SlateId,
    slot: RosterSlot,
    id: NflPlayerId,
) -> Result<Option<DraftAction>, AppError> {
    let value = PlayerOrDefenseId::Player(id);
    let status = draft_entry::service::slot_status(state, team, slate_id, slot, &value).await?;
    let picker = draft_entry::picker_path(slate_id.0, slot);
    Ok(status.map(|status| DraftAction {
        action: match status.is_picked {
            true => format!("{picker}/clear"),
            false => picker,
        },
        value: value.to_string(),
        is_picked: status.is_picked,
        over_cap: status.over_cap,
    }))
}

/// The share of the league's lineups on the slate that drafted the player, as
/// the player cards count it; `None` when the league has no lineups there.
async fn drafted_share(
    state: &AppState,
    slate: SlateId,
    league: i64,
    id: &NflPlayerId,
) -> Result<Option<f64>, AppError> {
    let entries = entries_store::by_contest(state.db.reader(), slate, league).await?;
    if entries.is_empty() {
        return Ok(None);
    }
    let ownership = compute_ownership(entries.iter().map(|entry| &entry.lineup));
    Ok(Some(ownership.player(id).unwrap_or(0.0)))
}

impl Outlook {
    fn new(row: &SalariedPlayer, ranks: PositionRanks, insights: &PlayerInsights) -> Self {
        let opponent = row.game.opponent_of(row.team);
        Self {
            position_rank: ranks
                .player
                .map(|rank| format!("{}{rank}", String::from(row.position))),
            matchup: ranks
                .matchup
                .map(|rank| Matchup::new(rank, opponent, row.position)),
            team_total: insights.implied_totals.map(|totals| TeamTotal {
                team: row.team.nickname(),
                points: format!(
                    "{:.1}",
                    if row.game.home_team == row.team {
                        totals.home
                    } else {
                        totals.away
                    }
                ),
            }),
        }
    }
}

impl WeekResult {
    fn new(
        row: &SalariedPlayer,
        score: PickScore,
        appearance: Appearance,
        drafted: Option<f64>,
    ) -> Self {
        let points = result_points(score.points, score.has_stats, appearance);
        Self {
            score: game_log::result(&row.game, row.team),
            points: points.map(format_points),
            points_tone: result_tone(points, row.projected_points),
            drafted: drafted.map(share_str),
            stats: score
                .stats
                .as_ref()
                .map(game_log::stat_groups)
                .unwrap_or_default(),
            snaps: game_log::snap_share(appearance),
        }
    }
}

/// Points against the projection as `PickInfo::projected_str` displays it.
fn result_tone(points: Option<f64>, projected: Option<f64>) -> &'static str {
    let displayed = projected.and_then(|projected| format!("{projected:.1}").parse().ok());
    live::projection_tone(points, displayed)
}

/// The official points, kept as a zero only when the snap counts show the
/// player took the field: a missing stat line otherwise means he did not.
fn result_points(points: Option<f64>, has_stats: bool, appearance: Appearance) -> Option<f64> {
    points.filter(|_| has_stats || matches!(appearance, Appearance::Played(_)))
}

impl Matchup {
    fn new(rank: MatchupRank, opponent: TeamAbbr, position: DfsPosition) -> Self {
        Self {
            rank: match (rank.fewest, rank.most) {
                (1, _) => "Fewest".into(),
                (_, 1) => "Most".into(),
                (fewest, most) if fewest <= most => format!("{}-fewest", ordinal(fewest)),
                (_, most) => format!("{}-most", ordinal(most)),
            },
            detail: format!(
                "{} allow {:.1} a game to {}s",
                opponent.nickname(),
                rank.allowed_per_game,
                String::from(position)
            ),
        }
    }
}

/// The player's price and stored projection in each of the season's slates.
fn season_prices(
    snapshot: &Snapshot,
    season: Season,
    id: &NflPlayerId,
) -> HashMap<Week, WeekPrice> {
    snapshot
        .slates()
        .filter(|slate| slate.season_week.season == season)
        .filter_map(|slate| {
            let row = snapshot.player(&slate.id, id)?;
            let price = WeekPrice {
                salary: row.salary,
                projected: row.projected_points,
            };
            Some((slate.season_week.week, price))
        })
        .collect()
}

fn latest_note(insights: &PlayerInsights) -> Option<LatestNote> {
    let note = insights.rotowire.as_ref()?;
    Some(LatestNote {
        headline: note.headline.clone(),
        date: note.published.map(short_date),
        link: insights.rotowire_url.clone(),
    })
}

/// `"Dec 13"`, Eastern.
pub(crate) fn short_date(instant: OffsetDateTime) -> String {
    month_day(to_eastern(instant).date())
}

/// `"Dec 13"`.
fn month_day(date: Date) -> String {
    date.format(format_description!("[month repr:short] [day padding:none]"))
        .unwrap_or_default()
}

fn ordinal(n: usize) -> String {
    let suffix = match (n % 10, n % 100) {
        (_, 11..=13) => "th",
        (1, _) => "st",
        (2, _) => "nd",
        (3, _) => "rd",
        _ => "th",
    };
    format!("{n}{suffix}")
}

/// `"vs"` at home, `"at"` away.
pub(super) fn versus(game: &Game, team: TeamAbbr) -> String {
    let place = if game.home_team == team { "vs" } else { "at" };
    format!("{place} {}", game.opponent_of(team).full_name())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn results_are_toned_against_the_projection_as_displayed() {
        assert_eq!(result_tone(Some(12.12), Some(12.14)), "over", "beat 12.1");
        assert_eq!(result_tone(Some(12.24), Some(12.25)), "over", "beat 12.2");
        assert_eq!(result_tone(Some(9.5), Some(18.0)), "under");
        assert_eq!(
            result_tone(None, Some(18.0)),
            "",
            "no points, nothing to beat"
        );
    }

    #[test]
    fn a_missing_stat_line_scores_zero_only_for_a_player_who_took_snaps() {
        let without_stats = |appearance| result_points(Some(0.0), false, appearance);
        assert_eq!(without_stats(Appearance::Played(Some(0.4))), Some(0.0));
        assert_eq!(without_stats(Appearance::Missed), None);
        assert_eq!(without_stats(Appearance::Unknown), None);
    }

    #[test]
    fn matchups_count_from_the_nearer_end() {
        let rank = |fewest| {
            let rank = MatchupRank {
                fewest,
                most: 33 - fewest,
                allowed_per_game: 14.23,
            };
            Matchup::new(rank, TeamAbbr::CIN, DfsPosition::Rb)
        };
        assert_eq!(rank(2).rank, "2nd-fewest");
        assert_eq!(rank(16).rank, "16th-fewest");
        assert_eq!(rank(20).rank, "13th-most");
        assert_eq!(rank(32).rank, "Most");
        assert_eq!(rank(2).detail, "Bengals allow 14.2 a game to RBs");
    }
}
