//! What outside providers know about one player, read on demand for the
//! player page. Each source fails on its own without hiding the others.

use std::collections::HashMap;

use nfl_model::{Game, NflPlayerId, Season, Week};
use tank01_data::{ImpliedTotals, PlayerStatus, Tank01Client};
use time::Date;

use crate::espn::{EspnClient, PlayerNews, PlayerOverview, RotowireNote};
use crate::live::tank01_game_id;
use crate::on_demand::OnDemand;
use crate::store::player_link;
use crate::{NflData, NflDataError, scoring};

#[derive(Default)]
pub(crate) struct InsightState {
    tank01: Option<Tank01Client>,
    espn: Option<EspnClient>,
    overviews: OnDemand<String, PlayerOverview>,
    statuses: OnDemand<String, PlayerStatus>,
    snaps: OnDemand<(String, Season), HashMap<String, Option<f64>>>,
    projections: OnDemand<String, HashMap<Week, f64>>,
    implied: OnDemand<String, Option<ImpliedTotals>>,
}

/// Whether a player took the field, as far as Tank01 knows.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Appearance {
    Unknown,
    Missed,
    /// With the share of the offense's snaps, 0 to 1, when reported.
    Played(Option<f64>),
}

#[derive(Debug, Clone, Default)]
pub struct PlayerInsights {
    pub rotowire: Option<RotowireNote>,
    /// The player's RotoWire page.
    pub rotowire_url: Option<String>,
    /// Stories that name the player, newest first.
    pub news: Vec<PlayerNews>,
    /// `None` too when it only repeats the RotoWire headline.
    pub injury_note: Option<String>,
    pub return_date: Option<Date>,
    /// Pregame projections by week, scored with our rules. Empty outside the
    /// provider's current season.
    pub projections: HashMap<Week, f64>,
    pub implied_totals: Option<ImpliedTotals>,
    snaps: Option<HashMap<String, Option<f64>>>,
}

impl PlayerInsights {
    pub fn appearance(&self, game: &Game) -> Appearance {
        let (Some(snaps), Some(game_id)) = (&self.snaps, tank01_game_id(game)) else {
            return Appearance::Unknown;
        };
        match snaps.get(&game_id) {
            Some(share) => Appearance::Played(*share),
            None => Appearance::Missed,
        }
    }
}

impl NflData {
    /// `upcoming` is the game to fetch betting totals for. Everything is empty
    /// for a player no source links to an ESPN id.
    pub async fn player_insights(
        &self,
        id: &NflPlayerId,
        season: Season,
        upcoming: Option<&Game>,
    ) -> Result<PlayerInsights, NflDataError> {
        let ids = [id.as_ref()];
        let (mut players, linked) = tokio::try_join!(
            async { Ok::<_, NflDataError>(self.nflverse.players_by_gsis(&ids).await?) },
            player_link::espn_id_for(self.store.reader(), id),
        )?;
        let (mut surname, mut espn_id) = players
            .remove(id.as_ref())
            .map(|player| (player.last_name, player.espn_id))
            .unwrap_or_default();
        espn_id = linked.or(espn_id);
        if surname.is_none() || espn_id.is_none() {
            let rostered = self
                .nflverse
                .weekly_roster_entries_by_gsis(&ids)
                .await?
                .remove(id.as_ref());
            if let Some(entry) = rostered {
                surname = surname.or(entry.last_name);
                espn_id = espn_id.or(entry.espn_id);
            }
        }
        let surname = surname.unwrap_or_default();
        let Some(espn_id) = espn_id else {
            return Ok(PlayerInsights::default());
        };

        let state = &self.insights;
        let current_season = season == self.season;
        let (overview, status, snaps, projections, implied_totals) = tokio::join!(
            state.overview(&espn_id),
            state.status(&espn_id),
            state.snaps(&espn_id, season),
            async {
                match current_season {
                    true => state.projections(&espn_id).await,
                    false => None,
                }
            },
            async { state.implied(tank01_game_id(upcoming?)?).await },
        );
        let overview = overview.unwrap_or_default();
        let status = status.unwrap_or_default();
        // Tank01 repeats RotoWire's headline behind a date.
        let injury_note = status.injury_note.filter(|note| {
            overview
                .rotowire
                .as_ref()
                .is_none_or(|latest| !note.ends_with(&latest.headline))
        });
        Ok(PlayerInsights {
            rotowire_url: status
                .rotowire_slug
                .map(|slug| format!("https://www.rotowire.com/football/player/{slug}")),
            rotowire: overview.rotowire,
            news: overview
                .news
                .into_iter()
                .filter(|story| {
                    mentions(&story.title, &surname)
                        || story
                            .description
                            .as_deref()
                            .is_some_and(|text| mentions(text, &surname))
                })
                .collect(),
            injury_note,
            return_date: status.return_date,
            projections: projections.unwrap_or_default(),
            implied_totals,
            snaps,
        })
    }
}

impl InsightState {
    pub(crate) fn new(tank01: Option<Tank01Client>, espn: Option<EspnClient>) -> Self {
        Self {
            tank01,
            espn,
            ..Self::default()
        }
    }

    async fn overview(&self, espn_id: &str) -> Option<PlayerOverview> {
        let client = self.espn.clone()?;
        self.overviews
            .get(espn_id.to_owned(), |id| async move {
                client.player_overview(&id).await
            })
            .await
    }

    async fn status(&self, espn_id: &str) -> Option<PlayerStatus> {
        let client = self.tank01.clone()?;
        self.statuses
            .get(espn_id.to_owned(), |id| async move {
                client.player_status(&id).await
            })
            .await
    }

    async fn snaps(&self, espn_id: &str, season: Season) -> Option<HashMap<String, Option<f64>>> {
        let client = self.tank01.clone()?;
        self.snaps
            .get((espn_id.to_owned(), season), |(id, season)| async move {
                client.snap_shares(&id, season).await
            })
            .await
    }

    async fn projections(&self, espn_id: &str) -> Option<HashMap<Week, f64>> {
        let client = self.tank01.clone()?;
        self.projections
            .get(espn_id.to_owned(), |id| async move {
                let weeks = client.player_projections(&id).await?;
                Ok::<_, tank01_data::LiveProviderError>(
                    weeks
                        .iter()
                        .map(|(week, stats)| (*week, scoring::score_projected_player(stats)))
                        .collect(),
                )
            })
            .await
    }

    async fn implied(&self, game_id: String) -> Option<ImpliedTotals> {
        let client = self.tank01.clone()?;
        self.implied
            .get(
                game_id,
                |id| async move { client.implied_totals(&id).await },
            )
            .await?
    }
}

fn mentions(text: &str, surname: &str) -> bool {
    let joins = |c: Option<char>| c.is_some_and(char::is_alphanumeric);
    !surname.is_empty()
        && text.match_indices(surname).any(|(start, found)| {
            !joins(text[..start].chars().next_back())
                && !joins(text[start + found.len()..].chars().next())
        })
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use time::macros::datetime;
    use utils::Secret;
    use wiremock::matchers::{method, path, path_regex};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;
    use crate::Tank01Config;
    use crate::test::test_support::TestNfl;
    use nfl_model::{Player, Season, SeasonWeek, TeamAbbr};

    #[test]
    fn stories_must_name_the_player_as_a_whole_word() {
        assert!(mentions("JSN, Hubbard come up big", "Hubbard"));
        assert!(mentions("How Lamb's route tree grew", "Lamb"));
        assert!(!mentions("Lambeau awaits the Dolphins", "Lamb"));
        assert!(!mentions("Any headline", ""));
    }

    async fn mount(server: &MockServer, endpoint: &str, response: ResponseTemplate) {
        Mock::given(method("GET"))
            .and(path(format!("/{endpoint}")))
            .respond_with(response)
            .mount(server)
            .await;
    }

    /// ESPN is down, Tank01 is up: the rest of the page still fills, and the
    /// snap list tells a missed game from a played one.
    #[tokio::test]
    async fn one_failed_source_leaves_the_others() {
        let server = MockServer::start().await;
        let ok = |body| ResponseTemplate::new(200).set_body_json(json!({ "body": body }));
        Mock::given(method("GET"))
            .and(path_regex("/overview$"))
            .respond_with(ResponseTemplate::new(500))
            .mount(&server)
            .await;
        mount(
            &server,
            "getNFLPlayerInfo",
            ok(json!({
                "injury": {"description": "Dec 8: Lamb (ankle) sat out."},
                "rotoWirePlayerIDFull": "ceedee-lamb-14411"
            })),
        )
        .await;
        mount(
            &server,
            "getNFLGamesForPlayer",
            ok(json!({"20261213_DAL@SEA": {"snapCounts": {"offSnapPct": "0.77"}}})),
        )
        .await;
        mount(
            &server,
            "getNFLProjections",
            ok(json!({"projections": [{"week": "Week_14", "Receiving": {"recYds": "80"}}]})),
        )
        .await;
        let nfl = TestNfl::new_with(Season(2026), |config| {
            config.tank01 = Some(Tank01Config::new(Secret::new("key")).with_base_url(server.uri()));
            config.espn_api_base = Some(server.uri());
        })
        .await;
        let game = |away, home| Game {
            game_id: "2026_14".into(),
            season_week: SeasonWeek::new(nfl.season(), Week(14)).unwrap(),
            kickoff: Some(datetime!(2026-12-13 18:00 UTC)),
            home_team: home,
            away_team: away,
            home_score: None,
            away_score: None,
        };
        nfl.import(
            &[Player {
                gsis_id: "00-CL".into(),
                espn_id: Some("4241389".into()),
                full_name: "CeeDee Lamb".into(),
                first_name: None,
                last_name: None,
                position: None,
                latest_team: None,
                headshot_url: None,
            }],
            &[game(TeamAbbr::DAL, TeamAbbr::SEA)],
        )
        .await;

        let insights = nfl
            .player_insights(&NflPlayerId("00-CL".into()), nfl.season(), None)
            .await
            .unwrap();

        assert!(insights.rotowire.is_none() && insights.news.is_empty());
        assert_eq!(
            insights.injury_note.as_deref(),
            Some("Dec 8: Lamb (ankle) sat out.")
        );
        assert_eq!(
            insights.rotowire_url.as_deref(),
            Some("https://www.rotowire.com/football/player/ceedee-lamb-14411")
        );
        assert_eq!(insights.projections[&Week(14)], 8.0);
        assert_eq!(
            insights.appearance(&game(TeamAbbr::DAL, TeamAbbr::SEA)),
            Appearance::Played(Some(0.77))
        );
        assert_eq!(
            insights.appearance(&game(TeamAbbr::DAL, TeamAbbr::LA)),
            Appearance::Missed
        );
        assert_eq!(
            PlayerInsights::default().appearance(&game(TeamAbbr::DAL, TeamAbbr::LA)),
            Appearance::Unknown
        );
    }
}
