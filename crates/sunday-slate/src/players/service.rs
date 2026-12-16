//! The player page's data.

use std::collections::HashMap;

use nfl_data::salaried_players::SalariedPlayer;
use nfl_data::scoring::{MatchupRank, PositionRanks};
use nfl_data::slates::SlateId;
use nfl_data::snapshot::Snapshot;
use nfl_data::{DfsPosition, Game, PlayerInsights, PlayerNews, Season, TeamAbbr, Week, to_eastern};
use time::macros::format_description;
use time::{Date, OffsetDateTime};

use crate::draft_entry;
use crate::entries::service::{PickInfo, silhouette_url};
use crate::entries::{NflPlayerId, PlayerOrDefenseId, RosterSlot};
use crate::fantasy_teams::FantasyTeamId;
use crate::injuries::InjuryChip;
use crate::nfl_teams::colors;
use crate::players::chart::PointsChart;
use crate::players::game_log::{self, GameRow, LogSources, WeekPrice};
use crate::{AppError, AppState, assets, avatars};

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
    /// This slate's price, projection, and matchup. `None` when the player is
    /// not on the slate.
    pub outlook: Option<Outlook>,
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

pub struct Outlook {
    pub pick: PickInfo,
    /// `"vs Cincinnati Bengals"`.
    pub opponent: String,
    /// `"RB2"`.
    pub position_rank: Option<String>,
    pub matchup: Option<Matchup>,
    /// What the betting line implies the player's team will score.
    pub team_total: Option<TeamTotal>,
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

/// The page for `id` on the contest's slate. `NotFound` when the slate is
/// unknown or no source knows the player.
pub async fn player_page(
    state: &AppState,
    slate_id: SlateId,
    id: NflPlayerId,
) -> Result<PlayerPage, AppError> {
    let snapshot = state.nfl.snapshot();
    let slate = snapshot.slate(&slate_id).ok_or(AppError::NotFound)?;
    let salaried = snapshot.player(&slate_id, &id).cloned();
    let season = slate.season_week.season;

    let avatar_ids = [PlayerOrDefenseId::Player(id.clone())];
    let (mut identities, avatars, stats, teams, games, ranks, insights) = tokio::try_join!(
        async { Ok::<_, AppError>(state.nfl.identify(std::slice::from_ref(&id)).await?) },
        avatars::by_id(&state.db, &avatar_ids),
        async { Ok(state.nfl.player_season_stats(&id, season).await?) },
        async { Ok(state.nfl.player_season_teams(&id, season).await?) },
        async { Ok(state.nfl.season_games(season).await?) },
        async {
            match &salaried {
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
            let upcoming = salaried.as_ref().map(|row| row.game.as_ref());
            Ok(state.nfl.player_insights(&id, season, upcoming).await?)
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
    let outlook = salaried.map(|row| Outlook::new(row, media.as_ref(), ranks, &insights));
    let avatar_url = match (&outlook, &media) {
        (Some(outlook), _) => outlook.pick.avatar_url(),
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
            chip: outlook.as_ref().and_then(|outlook| outlook.pick.injury()),
            note: insights.injury_note.clone(),
            expected_back: insights.return_date.map(month_day),
        },
        slate_name: slate.name.clone(),
        outlook,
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

impl Outlook {
    fn new(
        row: SalariedPlayer,
        media: Option<&crate::media::Media>,
        ranks: PositionRanks,
        insights: &PlayerInsights,
    ) -> Self {
        let opponent = row.game.opponent_of(row.team);
        Self {
            opponent: versus(&row.game, row.team),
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
            pick: PickInfo::new(row, media),
        }
    }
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
