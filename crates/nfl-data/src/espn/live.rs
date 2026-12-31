//! Live games: the clock and score from ESPN's scoreboard, and the stats from its fantasy game.

use nfl_model::{
    EspnPlayerId, Game, InjuryDesignation, LiveGame, LiveGamePhase, LiveGameSnapshot,
    LivePlayerStats, LiveSlate, LiveTeamStats, TeamAbbr,
};
use serde::Deserialize;
use time::macros::format_description;
use time::{Date, OffsetDateTime};

use super::EspnClient;
use super::fantasy::{FantasyPlayer, defense_stats, injuries, player_stats, pro_team};

/// What a betting line implies each team will score.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ImpliedTotals {
    pub away: f64,
    pub home: f64,
}

#[derive(Deserialize)]
struct Scoreboard {
    events: Vec<Event>,
}

#[derive(Deserialize)]
struct Event {
    id: String,
    status: Status,
    competitions: Vec<Competition>,
}

#[derive(Deserialize)]
struct Status {
    #[serde(rename = "type")]
    kind: StatusType,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct StatusType {
    state: String,
    /// `"9:14 - 3rd"`, `"Halftime"` or `"Final"`.
    short_detail: String,
}

#[derive(Deserialize)]
struct Competition {
    competitors: Vec<Competitor>,
    /// Only before kickoff.
    #[serde(default)]
    odds: Vec<Odds>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Odds {
    /// The points both teams are expected to score together.
    over_under: Option<f64>,
    /// The points the home team gives up; negative when it is the favorite.
    spread: Option<f64>,
}

#[derive(Deserialize)]
struct Competitor {
    score: String,
    team: Team,
}

#[derive(Deserialize)]
struct Team {
    id: String,
}

impl EspnClient {
    /// The current state of `slate`'s games. Leaves out a game that ESPN does not list.
    pub(crate) async fn live_games(
        &self,
        slate: &LiveSlate,
    ) -> Result<Vec<LiveGameSnapshot>, reqwest::Error> {
        let week = slate.games[0].season_week;
        let (events, fantasy) =
            tokio::try_join!(self.scoreboard(slate.date), self.fantasy_players(week))?;
        Ok(listed_games(slate, &events)
            .map(|(event, game)| LiveGameSnapshot {
                players: Some(players(event, &fantasy)),
                ruled_out: Some(ruled_out(&fantasy)),
                defenses: Some(defenses(&game.game, event, &fantasy)),
                ..game
            })
            .collect())
    }

    /// Like `live_games`, with only the clock and score. ESPN has these in the playoffs too.
    pub(crate) async fn games_without_stats(
        &self,
        slate: &LiveSlate,
    ) -> Result<Vec<LiveGameSnapshot>, reqwest::Error> {
        let events = self.scoreboard(slate.date).await?;
        Ok(listed_games(slate, &events).map(|(_, game)| game).collect())
    }

    /// The points that the betting line implies for each team; `None` without a line.
    pub(crate) async fn implied_totals(
        &self,
        game: &Game,
    ) -> Result<Option<ImpliedTotals>, reqwest::Error> {
        let Some(kickoff) = game.kickoff_eastern() else {
            return Ok(None);
        };
        let events = self.scoreboard(kickoff.date()).await?;
        Ok(find_event(&events, game.home_team, game.away_team).and_then(Event::implied_totals))
    }

    async fn scoreboard(&self, date: Date) -> Result<Vec<Event>, reqwest::Error> {
        let url = format!(
            "{}/apis/site/v2/sports/football/nfl/scoreboard",
            self.config.api_base.trim_end_matches('/'),
        );
        let date = date
            .format(format_description!("[year][month][day]"))
            .expect("a date has these parts");
        let scoreboard: Scoreboard = self
            .http
            .get(url)
            .query(&[("dates", date)])
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        Ok(scoreboard.events)
    }
}

impl Event {
    /// `None` when `team` is not playing.
    fn score(&self, team: TeamAbbr) -> Option<i32> {
        self.competitions
            .iter()
            .flat_map(|competition| &competition.competitors)
            .find(|side| side.team.id.parse().ok().and_then(pro_team) == Some(team))
            .and_then(|side| side.score.parse().ok())
    }

    fn implied_totals(&self) -> Option<ImpliedTotals> {
        let odds = self.competitions.first()?.odds.first()?;
        let (total, spread) = (odds.over_under?, odds.spread?);
        Some(ImpliedTotals {
            away: (total + spread) / 2.0,
            home: (total - spread) / 2.0,
        })
    }
}

fn find_event(events: &[Event], home: TeamAbbr, away: TeamAbbr) -> Option<&Event> {
    events
        .iter()
        .find(|event| event.score(home).is_some() && event.score(away).is_some())
}

/// The games of `slate` that ESPN lists, without their stats.
fn listed_games<'a>(
    slate: &'a LiveSlate,
    events: &'a [Event],
) -> impl Iterator<Item = (&'a Event, LiveGameSnapshot)> {
    let now = OffsetDateTime::now_utc();
    slate.games.iter().filter_map(move |game| {
        let event = find_event(events, game.home_team, game.away_team)?;
        Some((event, snapshot(game, event, now)))
    })
}

fn snapshot(game: &LiveGame, event: &Event, observed_at: OffsetDateTime) -> LiveGameSnapshot {
    let status = &event.status.kind;
    let phase = match status.state.as_str() {
        "pre" => LiveGamePhase::Scheduled,
        "in" => LiveGamePhase::InProgress,
        "post" => LiveGamePhase::Final,
        _ => LiveGamePhase::Unknown,
    };
    let (clock, period) = match status.short_detail.split_once(" - ") {
        // Before the game this is its date and kickoff time.
        _ if phase == LiveGamePhase::Scheduled => (None, None),
        Some((clock, period)) => (Some(clock), Some(period)),
        None => (None, Some(status.short_detail.as_str())),
    };
    LiveGameSnapshot {
        game: game.clone(),
        observed_at,
        phase,
        period: period.map(Into::into),
        clock: clock.map(Into::into),
        home_score: event.score(game.home_team),
        away_score: event.score(game.away_team),
        players: None,
        ruled_out: None,
        defenses: None,
    }
}

fn defenses(game: &LiveGame, event: &Event, fantasy: &[FantasyPlayer]) -> Vec<LiveTeamStats> {
    let stats = |team| {
        fantasy
            .iter()
            .filter(|player| player.defense() == Some(team))
            .find_map(|player| player.game_stats(&event.id))
    };
    [
        (game.home_team, game.away_team),
        (game.away_team, game.home_team),
    ]
    .into_iter()
    .filter_map(|(team, opponent)| {
        let (stats, opposing) = (stats(team)?, stats(opponent)?);
        let line = defense_stats(stats);
        // Our rules do not charge a defense for touchdowns and conversions that the
        // opponent's defense and special teams scored.
        let not_charged = 6.0 * opposing.sum(&[93, 101, 102]) + 2.0 * opposing.sum(&[206]);
        Some(LiveTeamStats {
            team,
            opponent,
            sacks: line.sacks as u32,
            interceptions: line.interceptions as u32,
            fumble_recoveries: line.fumble_recoveries as u32,
            safeties: line.safeties as u32,
            touchdowns: line.touchdowns as u32,
            blocked_kicks: line.blocked_kicks as u32,
            conversion_returns: line.conversion_returns as u32,
            points_allowed: line
                .points_allowed
                .map(|allowed| (allowed - not_charged) as i32),
        })
    })
    .collect()
}

/// Players who have done nothing yet are left out.
fn players(event: &Event, fantasy: &[FantasyPlayer]) -> Vec<LivePlayerStats> {
    fantasy
        .iter()
        .filter(|player| player.defense().is_none())
        .filter_map(|player| {
            let stats = player
                .game_stats(&event.id)
                .filter(|stats| !stats.is_empty())?;
            let line = player_stats(stats);
            Some(LivePlayerStats {
                espn_id: Some(player.espn_id()),
                sleeper_id: None,
                name: Some(player.name()),
                team: pro_team(player.pro_team_id),
                position: None,
                attempts: stats.sum(&[0]) as u32,
                completions: stats.sum(&[1]) as u32,
                passing_yards: line.passing_yards as i32,
                passing_tds: line.passing_tds as u32,
                passing_interceptions: line.passing_interceptions as u32,
                rushing_attempts: stats.sum(&[23]) as u32,
                rushing_yards: line.rushing_yards as i32,
                rushing_tds: line.rushing_tds as u32,
                targets: stats.sum(&[58]) as u32,
                receptions: line.receptions as u32,
                receiving_yards: line.receiving_yards as i32,
                receiving_tds: line.receiving_tds as u32,
                fumbles_lost: line.fumbles_lost as u32,
                two_point_conversions: line.two_point_conversions as u32,
                special_teams_tds: line.special_teams_tds as u32,
                fumble_recovery_tds: line.fumble_recovery_tds as u32,
            })
        })
        .collect()
}

fn ruled_out(fantasy: &[FantasyPlayer]) -> Vec<EspnPlayerId> {
    injuries(fantasy)
        .entries
        .into_iter()
        .filter(|entry| entry.designation == InjuryDesignation::Out)
        .map(|entry| entry.espn_id)
        .collect()
}

#[cfg(test)]
mod tests {
    use nfl_fakes::FakeEspn;
    use nfl_model::{Season, SeasonWeek, Week};
    use time::macros::date;

    use super::*;
    use crate::test::test_support::espn_config;

    /// The samples have CLE at BAL and TEN at LV as recorded at one moment, and ATL at MIN
    /// from another week, in which the Vikings returned a kick for a touchdown.
    #[tokio::test]
    async fn recorded_games_have_their_scores_and_stats() {
        let espn = FakeEspn::start().await;
        espn.set_fantasy(include_str!("samples/fantasy.json"));
        espn.set_scoreboard(include_str!("samples/scoreboard.json"));
        let client = EspnClient::new(espn_config(&espn)).unwrap();
        let game = |away_team, home_team| LiveGame {
            game_id: String::new(),
            season_week: SeasonWeek::new(Season(2026), Week(16)).unwrap(),
            kickoff: None,
            home_team,
            away_team,
        };
        let slate = LiveSlate {
            date: date!(2026 - 12 - 27),
            games: vec![
                game(TeamAbbr::CLE, TeamAbbr::BAL),
                game(TeamAbbr::TEN, TeamAbbr::LV),
                game(TeamAbbr::ATL, TeamAbbr::MIN),
                game(TeamAbbr::BUF, TeamAbbr::KC),
            ],
        };

        let games = client.live_games(&slate).await.unwrap();

        assert_eq!(
            games[0].ruled_out,
            Some(vec![EspnPlayerId("4360939".into())]),
            "Rashod Bateman"
        );
        let states: Vec<_> = games
            .iter()
            .map(|game| {
                (
                    game.phase,
                    game.clock.as_deref(),
                    game.period.as_deref(),
                    game.home_score,
                    game.away_score,
                )
            })
            .collect();
        assert_eq!(
            states,
            [
                (
                    LiveGamePhase::InProgress,
                    Some("9:14"),
                    Some("3rd"),
                    Some(13),
                    Some(6)
                ),
                (LiveGamePhase::Scheduled, None, None, Some(0), Some(0)),
                (
                    LiveGamePhase::Final,
                    None,
                    Some("Final"),
                    Some(28),
                    Some(14)
                ),
            ],
            "BUF at KC is not on the scoreboard"
        );
        let [cle_bal, _, atl_min] = &games[..] else {
            unreachable!()
        };

        let players = cle_bal.players.as_ref().unwrap();
        let names: Vec<_> = players
            .iter()
            .filter_map(|row| row.name.as_deref())
            .collect();
        assert_eq!(
            names,
            ["Derrick Henry", "Jacoby Brissett", "Justice Hill"],
            "players without a stat are left out"
        );
        let brissett = &players[1];
        assert_eq!(brissett.espn_id.as_ref().unwrap().0, "2578570");
        assert_eq!((brissett.completions, brissett.attempts), (11, 18));
        assert_eq!((brissett.passing_yards, brissett.rushing_yards), (113, 14));
        assert_eq!(players[2].rushing_tds, 1);

        let line = |game: &LiveGameSnapshot, team| {
            let defenses = game.defenses.as_ref().unwrap();
            let row = defenses.iter().find(|row| row.team == team).unwrap();
            (
                row.sacks,
                row.interceptions,
                row.touchdowns,
                row.points_allowed,
            )
        };
        assert_eq!(line(cle_bal, TeamAbbr::BAL), (4, 0, 0, Some(6)));
        assert_eq!(line(atl_min, TeamAbbr::MIN), (3, 3, 1, Some(14)));
        assert_eq!(
            line(atl_min, TeamAbbr::ATL),
            (1, 1, 0, Some(22)),
            "of the 28 points, the kick return's 6 are not charged to the defense"
        );
    }
}
