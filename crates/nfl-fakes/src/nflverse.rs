use std::iter::repeat_n;
use std::sync::{Arc, Mutex};

use nfl_model::{
    Game, Player, PlayerWeekStats, Season, SeasonWeek, TeamWeekStats, WeeklyRosterEntry, to_eastern,
};
use serde::Serialize;
use serde_json::json;
use wiremock::matchers::{method, path_regex};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

const LISTINGS: &str = "/repos/nflverse/nflverse-data/releases/tags/";
const DOWNLOADS: &str = "/nflverse/nflverse-data/releases/download/";

/// The nflverse releases for one season. It answers 404 to any other request.
pub struct FakeNflverse {
    server: MockServer,
    data: Arc<Mutex<Data>>,
}

#[derive(Default)]
struct Data {
    /// Counts the changes, so that every sync after one downloads the files again.
    revision: u32,
    players: Vec<Player>,
    games: Vec<Game>,
    player_stats: Vec<PlayerWeekStats>,
    team_stats: Vec<TeamWeekStats>,
    rosters: Vec<WeeklyRosterEntry>,
    snap_counts: Vec<SnapCount>,
}

/// A player's share of the offense's snaps in one game, 0 to 1.
#[derive(Clone)]
pub struct SnapCount {
    pub gsis_id: &'static str,
    pub game_id: &'static str,
    pub share: f64,
}

impl FakeNflverse {
    pub async fn start(season: Season) -> Self {
        let server = MockServer::start().await;
        let data: Arc<Mutex<Data>> = Arc::default();

        let listed = Arc::clone(&data);
        let base = server.uri();
        Mock::given(method("GET"))
            .and(path_regex(format!("^{LISTINGS}")))
            .respond_with(move |request: &Request| {
                let tag = &request.url.path()[LISTINGS.len()..];
                let Some(name) = asset_name(tag, season) else {
                    return ResponseTemplate::new(404);
                };
                ResponseTemplate::new(200).set_body_json(json!({ "assets": [{
                    "name": name,
                    "updated_at": format!("revision {}", listed.lock().unwrap().revision),
                    "browser_download_url": format!("{base}{DOWNLOADS}{tag}/{name}"),
                }]}))
            })
            .mount(&server)
            .await;

        let downloaded = Arc::clone(&data);
        Mock::given(method("GET"))
            .and(path_regex(format!("^{DOWNLOADS}")))
            .respond_with(move |request: &Request| {
                let asset = &request.url.path()[DOWNLOADS.len()..];
                match asset.split_once('/') {
                    Some((tag, name)) if asset_name(tag, season).as_deref() == Some(name) => {
                        ResponseTemplate::new(200)
                            .set_body_bytes(downloaded.lock().unwrap().file(tag))
                    }
                    _ => ResponseTemplate::new(404),
                }
            })
            .mount(&server)
            .await;

        Self { server, data }
    }

    /// The address to use as `NflDataConfig::github_api_base`.
    pub fn uri(&self) -> String {
        self.server.uri()
    }

    pub async fn request_count(&self) -> usize {
        self.server
            .received_requests()
            .await
            .expect("requests are recorded")
            .len()
    }

    /// Adds players and games. One with a known id replaces the earlier one.
    pub fn publish(&self, players: &[Player], games: &[Game]) {
        let mut data = self.data.lock().unwrap();
        data.players
            .retain(|old| players.iter().all(|new| new.gsis_id != old.gsis_id));
        data.players.extend_from_slice(players);
        data.games
            .retain(|old| games.iter().all(|new| new.game_id != old.game_id));
        data.games.extend_from_slice(games);
        data.revision += 1;
    }

    /// Replaces the season's stats. A defense's game must be published first.
    pub fn publish_stats(&self, players: &[PlayerWeekStats], teams: &[TeamWeekStats]) {
        let mut data = self.data.lock().unwrap();
        data.player_stats = players.to_vec();
        data.team_stats = teams.to_vec();
        data.revision += 1;
    }

    /// Replaces the season's weekly rosters.
    pub fn publish_rosters(&self, entries: &[WeeklyRosterEntry]) {
        let mut data = self.data.lock().unwrap();
        data.rosters = entries.to_vec();
        data.revision += 1;
    }

    /// Replaces the season's snap counts.
    pub fn publish_snap_counts(&self, counts: &[SnapCount]) {
        let mut data = self.data.lock().unwrap();
        data.snap_counts = counts.to_vec();
        data.revision += 1;
    }
}

/// The file a release holds for `season`.
fn asset_name(tag: &str, season: Season) -> Option<String> {
    Some(match tag {
        "schedules" => "games.csv".to_owned(),
        "players" => "players.csv".to_owned(),
        "weekly_rosters" => format!("roster_weekly_{season}.csv"),
        "stats_player" => format!("stats_player_week_{season}.csv"),
        "pbp" => format!("play_by_play_{season}.csv"),
        "snap_counts" => format!("snap_counts_{season}.csv"),
        _ => return None,
    })
}

impl Data {
    fn file(&self, tag: &str) -> Vec<u8> {
        match tag {
            "schedules" => csv(self.games.iter().map(GameRow::from)),
            "players" => csv(self.players.iter().map(PlayerRow::from)),
            "stats_player" => csv(self.player_stats.iter().map(PlayerStatsRow::from)),
            "pbp" => csv(self.team_stats.iter().flat_map(|line| self.plays(line))),
            "snap_counts" => csv(self.snap_counts.iter().map(SnapCountRow::from)),
            _ => csv(self.rosters.iter().map(RosterRow::from)),
        }
    }

    /// Plays that add up to one defense's line.
    fn plays<'a>(&'a self, line: &'a TeamWeekStats) -> Vec<PlayRow<'a>> {
        let game = self
            .games
            .iter()
            .find(|game| game.game_id == line.game_id)
            .expect("a defense's game is published before its stats");
        let play = PlayRow {
            game_id: &game.game_id,
            season: line.season_week.season.0,
            week: line.season_week.week.0,
            season_type: season_type(line.season_week),
            home_team: game.home_team.as_str(),
            away_team: game.away_team.as_str(),
            posteam: line.opponent.as_str(),
            defteam: line.team.as_str(),
            ..PlayRow::default()
        };
        // One play counts for nothing, so a defense without a single stat still played.
        let mut plays = vec![play];
        let mut add = |count: u32, play| plays.extend(repeat_n(play, count as usize));
        add(line.sacks, PlayRow { sack: 1, ..play });
        add(
            line.interceptions,
            PlayRow {
                interception: 1,
                ..play
            },
        );
        add(line.safeties, PlayRow { safety: 1, ..play });
        add(
            line.blocked_kicks,
            PlayRow {
                punt_blocked: 1,
                ..play
            },
        );
        add(
            line.conversion_returns,
            PlayRow {
                defensive_two_point_conv: 1,
                ..play
            },
        );
        add(
            line.fumble_recoveries,
            PlayRow {
                fumbled_1_team: play.posteam,
                fumble_recovery_1_team: play.defteam,
                ..play
            },
        );
        add(
            line.touchdowns,
            PlayRow {
                touchdown: 1,
                td_team: play.defteam,
                ..play
            },
        );
        let points = u32::try_from(line.points_allowed).expect("points are not negative");
        add(
            points / 3,
            PlayRow {
                field_goal_result: "made",
                ..play
            },
        );
        add(
            points % 3,
            PlayRow {
                extra_point_result: "good",
                ..play
            },
        );
        plays
    }
}

/// The rows as CSV, with their field names as the header.
fn csv<T: Serialize>(rows: impl Iterator<Item = T>) -> Vec<u8> {
    let mut writer = csv::Writer::from_writer(Vec::new());
    for row in rows {
        writer.serialize(row).expect("a row is flat");
    }
    writer.into_inner().expect("writing to memory")
}

fn season_type(week: SeasonWeek) -> &'static str {
    if week.postseason() { "POST" } else { "REG" }
}

#[derive(Serialize)]
struct GameRow<'a> {
    game_id: &'a str,
    season: u16,
    game_type: &'static str,
    week: u8,
    gameday: String,
    gametime: Option<String>,
    away_team: &'a str,
    away_score: Option<i32>,
    home_team: &'a str,
    home_score: Option<i32>,
}

impl<'a> From<&'a Game> for GameRow<'a> {
    fn from(game: &'a Game) -> Self {
        let kickoff = game.kickoff.map(to_eastern);
        Self {
            game_id: &game.game_id,
            season: game.season_week.season.0,
            game_type: season_type(game.season_week),
            week: game.season_week.week.0,
            // nflverse gives every game a date, even one without a time.
            gameday: kickoff.map_or_else(
                || format!("{}-09-01", game.season_week.season),
                |kickoff| kickoff.date().to_string(),
            ),
            gametime: kickoff
                .map(|kickoff| format!("{:02}:{:02}", kickoff.hour(), kickoff.minute())),
            away_team: game.away_team.as_str(),
            away_score: game.away_score,
            home_team: game.home_team.as_str(),
            home_score: game.home_score,
        }
    }
}

#[derive(Serialize)]
struct PlayerRow<'a> {
    gsis_id: &'a str,
    espn_id: Option<&'a str>,
    pfr_id: String,
    display_name: &'a str,
    first_name: Option<&'a str>,
    last_name: Option<&'a str>,
    position: Option<&'a str>,
    latest_team: Option<&'a str>,
    headshot: Option<&'a str>,
}

impl<'a> From<&'a Player> for PlayerRow<'a> {
    fn from(player: &'a Player) -> Self {
        Self {
            gsis_id: &player.gsis_id,
            espn_id: player.espn_id.as_deref(),
            pfr_id: pfr_id(&player.gsis_id),
            display_name: &player.full_name,
            first_name: player.first_name.as_deref(),
            last_name: player.last_name.as_deref(),
            position: player.position.as_deref(),
            latest_team: player.latest_team.as_ref().map(|team| team.as_str()),
            headshot: player.headshot_url.as_deref(),
        }
    }
}

/// Unlike the GSIS id, so that mixing them up fails.
fn pfr_id(gsis_id: &str) -> String {
    format!("pfr {gsis_id}")
}

#[derive(Serialize)]
struct SnapCountRow {
    game_id: &'static str,
    pfr_player_id: String,
    offense_pct: f64,
}

impl From<&SnapCount> for SnapCountRow {
    fn from(count: &SnapCount) -> Self {
        Self {
            game_id: count.game_id,
            pfr_player_id: pfr_id(count.gsis_id),
            offense_pct: count.share,
        }
    }
}

#[derive(Serialize)]
struct RosterRow<'a> {
    season: u16,
    week: u8,
    team: &'a str,
    position: Option<&'a str>,
    full_name: &'a str,
    last_name: Option<&'a str>,
    gsis_id: Option<&'a str>,
    espn_id: Option<&'a str>,
    sleeper_id: Option<&'a str>,
    rotowire_id: Option<&'a str>,
}

impl<'a> From<&'a WeeklyRosterEntry> for RosterRow<'a> {
    fn from(entry: &'a WeeklyRosterEntry) -> Self {
        Self {
            season: entry.season_week.season.0,
            week: entry.season_week.week.0,
            team: entry.team.as_str(),
            position: entry.position.as_deref(),
            full_name: &entry.full_name,
            last_name: entry.last_name.as_deref(),
            gsis_id: entry.gsis_id.as_deref(),
            espn_id: entry.espn_id.as_deref(),
            sleeper_id: entry.sleeper_id.as_deref(),
            rotowire_id: entry.rotowire_id.as_deref(),
        }
    }
}

#[derive(Serialize)]
struct PlayerStatsRow<'a> {
    player_id: &'a str,
    season: u16,
    week: u8,
    season_type: &'static str,
    team: &'a str,
    opponent_team: Option<&'a str>,
    completions: u32,
    attempts: u32,
    passing_yards: i32,
    passing_tds: u32,
    passing_interceptions: u32,
    carries: u32,
    rushing_yards: i32,
    rushing_tds: u32,
    fumbles_lost_total: u32,
    rushing_2pt_conversions: u32,
    receptions: u32,
    targets: u32,
    receiving_yards: i32,
    receiving_tds: u32,
    special_teams_tds: u32,
    fumble_recovery_tds: u32,
}

impl<'a> From<&'a PlayerWeekStats> for PlayerStatsRow<'a> {
    fn from(stats: &'a PlayerWeekStats) -> Self {
        Self {
            player_id: &stats.gsis_id,
            season: stats.season_week.season.0,
            week: stats.season_week.week.0,
            season_type: season_type(stats.season_week),
            team: stats.team.as_str(),
            opponent_team: stats.opponent.as_ref().map(|team| team.as_str()),
            completions: stats.completions,
            attempts: stats.attempts,
            passing_yards: stats.passing_yards,
            passing_tds: stats.passing_tds,
            passing_interceptions: stats.passing_interceptions,
            carries: stats.rushing_attempts,
            rushing_yards: stats.rushing_yards,
            rushing_tds: stats.rushing_tds,
            fumbles_lost_total: stats.fumbles_lost,
            rushing_2pt_conversions: stats.two_point_conversions,
            receptions: stats.receptions,
            targets: stats.targets,
            receiving_yards: stats.receiving_yards,
            receiving_tds: stats.receiving_tds,
            special_teams_tds: stats.special_teams_tds,
            fumble_recovery_tds: stats.fumble_recovery_tds,
        }
    }
}

#[derive(Clone, Copy, Default, Serialize)]
struct PlayRow<'a> {
    game_id: &'a str,
    season: u16,
    week: u8,
    season_type: &'static str,
    home_team: &'a str,
    away_team: &'a str,
    posteam: &'a str,
    defteam: &'a str,
    sack: u8,
    interception: u8,
    safety: u8,
    punt_blocked: u8,
    defensive_two_point_conv: u8,
    fumbled_1_team: &'a str,
    fumble_recovery_1_team: &'a str,
    touchdown: u8,
    td_team: &'a str,
    field_goal_result: &'static str,
    extra_point_result: &'static str,
}
