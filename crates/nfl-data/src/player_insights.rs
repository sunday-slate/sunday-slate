//! What outside providers know about one player, read on demand for the
//! player page. Each source fails on its own without hiding the others.

use std::collections::HashMap;

use nfl_model::{Game, NflPlayerId, Season};
use time::Date;

use crate::espn::{
    EspnClient, ImpliedTotals, InjuryNote, PlayerNews, PlayerOverview, RotowireNote,
};
use crate::on_demand::OnDemand;
use crate::store::player_link;
use crate::{NflData, NflDataError};

#[derive(Default)]
pub(crate) struct InsightState {
    espn: Option<EspnClient>,
    overviews: OnDemand<String, PlayerOverview>,
    injury_notes: OnDemand<(), HashMap<String, InjuryNote>>,
    implied: OnDemand<String, Option<ImpliedTotals>>,
}

/// Whether a player took the field, as far as nflverse knows.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Appearance {
    Unknown,
    Missed,
    /// With the share of the offense's snaps, 0 to 1.
    Played(f64),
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
    pub implied_totals: Option<ImpliedTotals>,
    /// The share of the offense's snaps by game id. `None` for a game the player missed; leaves
    /// out the games without counts.
    snaps: HashMap<String, Option<f64>>,
}

impl PlayerInsights {
    pub fn appearance(&self, game: &Game) -> Appearance {
        match self.snaps.get(&game.game_id) {
            None => Appearance::Unknown,
            Some(None) => Appearance::Missed,
            Some(Some(share)) => Appearance::Played(*share),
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
            player_link::page_ids(self.store.reader(), id),
        )?;
        let (mut surname, mut espn_id) = players
            .remove(id.as_ref())
            .map(|player| (player.last_name, player.espn_id))
            .unwrap_or_default();
        espn_id = linked.espn.or(espn_id);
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
        let (overview, injury, snaps, implied_totals) = tokio::join!(
            state.overview(&espn_id),
            state.injury(&espn_id),
            self.nflverse.player_snap_shares(id.as_ref(), season),
            async { state.implied(upcoming?).await },
        );
        let overview = overview.unwrap_or_default();
        let injury = injury.unwrap_or_default();
        let injury_note = injury.note.filter(|note| {
            overview
                .rotowire
                .as_ref()
                .is_none_or(|latest| !note.ends_with(&latest.headline))
        });
        Ok(PlayerInsights {
            rotowire_url: linked
                .rotowire
                .map(|id| format!("https://www.rotowire.com/football/player.php?id={id}")),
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
            return_date: injury.return_date,
            implied_totals,
            snaps: snaps?,
        })
    }
}

impl InsightState {
    pub(crate) fn new(espn: Option<EspnClient>) -> Self {
        Self {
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

    async fn injury(&self, espn_id: &str) -> Option<InjuryNote> {
        let client = self.espn.clone()?;
        let mut notes = self
            .injury_notes
            .get((), |()| async move { client.injury_notes().await })
            .await?;
        notes.remove(espn_id)
    }

    async fn implied(&self, game: &Game) -> Option<ImpliedTotals> {
        let client = self.espn.clone()?;
        let game = game.clone();
        self.implied
            .get(game.game_id.clone(), |_| async move {
                client.implied_totals(&game).await
            })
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
    use nfl_fakes::{FakeEspn, SnapCount};
    use time::macros::{date, datetime};

    use super::*;
    use crate::store::PlayerLink;
    use crate::test::factories;
    use crate::test::test_support::{TestNfl, espn_config};
    use nfl_model::{Player, Season, SeasonWeek, TeamAbbr, Week, WeeklyRosterEntry};

    #[test]
    fn stories_must_name_the_player_as_a_whole_word() {
        assert!(mentions("JSN, Hubbard come up big", "Hubbard"));
        assert!(mentions("How Lamb's route tree grew", "Lamb"));
        assert!(!mentions("Lambeau awaits the Dolphins", "Lamb"));
        assert!(!mentions("Any headline", ""));
    }

    #[tokio::test]
    async fn the_injury_note_and_return_date_come_from_espn() {
        let espn = FakeEspn::start().await;
        espn.set_injuries(include_str!("espn/samples/injuries.json"));
        let nfl = TestNfl::new_with(Season(2025), |config| {
            config.espn = Some(espn_config(&espn));
        })
        .await;
        let players = [
            ("00-NOTE", "4361307"),
            ("00-DATE", "4428512"),
            ("00-HEALTHY", "4373626"),
        ]
        .map(|(id, espn_id)| Player {
            espn_id: Some(espn_id.into()),
            ..factories::player(id, id)
        });
        let game = factories::game_at("game", 14, datetime!(2025-12-07 18:00 UTC));
        nfl.import(&players, &[game]).await;
        let injury = async |id: &str| {
            let insights = nfl
                .player_insights(&NflPlayerId(id.into()), nfl.season(), None)
                .await
                .unwrap();
            (insights.injury_note, insights.return_date)
        };

        let note = "McBride was limited at Wednesday's practice due to a knee injury, \
                    Darren Urban of the Cardinals' official site reports.";
        let back = Some(date!(2027 - 01 - 03));
        assert_eq!(injury("00-NOTE").await, (Some(note.into()), back));
        assert_eq!(injury("00-DATE").await, (None, back));
        assert_eq!(injury("00-HEALTHY").await, (None, None));
    }

    #[tokio::test]
    async fn the_rotowire_link_has_the_id_from_the_players_roster_entry() {
        let nfl = TestNfl::new(Season(2025)).await;
        let lamb = Player {
            espn_id: Some("4241389".into()),
            ..factories::player("00-CL", "CeeDee Lamb")
        };
        let game = factories::game_at("game", 14, datetime!(2025-12-07 18:00 UTC));
        nfl.import(&[lamb], &[game]).await;
        nfl.import_rosters(&[WeeklyRosterEntry {
            season_week: SeasonWeek::new(Season(2025), Week(14)).unwrap(),
            team: TeamAbbr::DAL,
            gsis_id: Some("00-CL".into()),
            espn_id: None,
            sleeper_id: None,
            rotowire_id: Some("14411".into()),
            full_name: "CeeDee Lamb".into(),
            last_name: Some("Lamb".into()),
            position: Some("WR".into()),
        }])
        .await;
        let link = PlayerLink {
            fd_player_id: Some(1),
            gsis_player_id: "00-CL".into(),
            espn_player_id: None,
        };
        player_link::save_links(&nfl.store, &[link]).await.unwrap();
        nfl.store_missing_roster_ids().await.unwrap();

        let insights = nfl
            .player_insights(&NflPlayerId("00-CL".into()), nfl.season(), None)
            .await
            .unwrap();

        assert_eq!(
            insights.rotowire_url.as_deref(),
            Some("https://www.rotowire.com/football/player.php?id=14411")
        );
    }

    #[tokio::test]
    async fn the_team_totals_come_from_espns_betting_line() {
        let espn = FakeEspn::start().await;
        espn.set_scoreboard(include_str!("espn/samples/scoreboard.json"));
        let nfl = TestNfl::new_with(Season(2025), |config| {
            config.espn = Some(espn_config(&espn));
        })
        .await;
        let game = Game {
            away_team: TeamAbbr::TEN,
            home_team: TeamAbbr::LV,
            ..factories::game_at("game", 16, datetime!(2025-12-21 18:00 UTC))
        };
        let player = Player {
            espn_id: Some("1".into()),
            ..factories::player("00-A", "A")
        };
        nfl.import(&[player], std::slice::from_ref(&game)).await;

        let insights = nfl
            .player_insights(&NflPlayerId("00-A".into()), nfl.season(), Some(&game))
            .await
            .unwrap();

        assert_eq!(
            insights.implied_totals,
            Some(ImpliedTotals {
                away: 24.75,
                home: 27.75
            })
        );
    }

    #[tokio::test]
    async fn the_snap_share_comes_from_nflverse() {
        let nfl = TestNfl::new(Season(2025)).await;
        let games = ["played", "missed", "not counted yet"]
            .map(|id| factories::game_at(id, 14, datetime!(2025-12-07 18:00 UTC)));
        let lamb = Player {
            espn_id: Some("4241389".into()),
            ..factories::player("00-CL", "CeeDee Lamb")
        };
        nfl.upstream.publish_snap_counts(&[
            SnapCount {
                gsis_id: "00-CL",
                game_id: "played",
                share: 0.77,
            },
            SnapCount {
                gsis_id: "00-OTHER",
                game_id: "missed",
                share: 1.0,
            },
        ]);
        nfl.import(&[lamb], &games).await;

        let insights = nfl
            .player_insights(&NflPlayerId("00-CL".into()), nfl.season(), None)
            .await
            .unwrap();

        assert_eq!(
            games.map(|game| insights.appearance(&game)),
            [
                Appearance::Played(0.77),
                Appearance::Missed,
                Appearance::Unknown,
            ]
        );
    }
}
