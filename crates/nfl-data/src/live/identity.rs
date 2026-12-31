//! Matches box-score rows to GSIS ids: by ESPN or Sleeper id first, then by
//! normalized name, team and position.

use std::collections::{BTreeSet, HashMap, HashSet};

use nfl_model::{
    EspnPlayerId, LivePlayerStats, NflPlayerId, Player, SeasonWeek, TeamAbbr, WeeklyRosterEntry,
};

use crate::store::player_link;
use crate::{NflData, NflDataError};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum IdentityMatch {
    Matched(NflPlayerId),
    Unresolved,
    Ambiguous(BTreeSet<NflPlayerId>),
}

#[derive(Debug, Clone)]
pub(crate) struct IdentityRecord {
    pub(crate) gsis_id: NflPlayerId,
    pub(crate) team: Option<TeamAbbr>,
    pub(crate) position: Option<String>,
    pub(crate) espn_ids: BTreeSet<String>,
    pub(crate) has_sleeper_id: bool,
    pub(crate) normalized_names: BTreeSet<String>,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct LiveIdentityIndex {
    by_espn: HashMap<String, BTreeSet<NflPlayerId>>,
    by_sleeper: HashMap<String, NflPlayerId>,
    by_name: HashMap<(String, String, String), BTreeSet<NflPlayerId>>,
    by_gsis: HashMap<NflPlayerId, IdentityRecord>,
}

impl LiveIdentityIndex {
    /// `by_sleeper` has the linked players by Sleeper id.
    pub(crate) fn from_sources(
        players: &[Player],
        rosters: &[WeeklyRosterEntry],
        by_sleeper: HashMap<String, NflPlayerId>,
    ) -> Self {
        let mut facts = HashMap::<NflPlayerId, IdentityFacts>::new();
        for player in players {
            let gsis_id = NflPlayerId(player.gsis_id.clone());
            let facts = facts.entry(gsis_id).or_default();
            facts.add_name(&player.full_name);
            facts.add_espn(player.espn_id.as_deref());
            facts.add_global_team(player.latest_team.as_ref());
            facts.add_global_position(player.position.as_deref());
        }
        for roster in rosters {
            let Some(gsis) = roster.gsis_id.as_deref().filter(|id| !id.is_empty()) else {
                continue;
            };
            let facts = facts.entry(NflPlayerId(gsis.to_owned())).or_default();
            facts.add_name(&roster.full_name);
            facts.add_espn(roster.espn_id.as_deref());
            facts.weekly = true;
            facts.weekly_teams.insert(roster.team.as_str().to_owned());
            if let Some(position) = roster.position.as_deref() {
                facts.weekly_positions.insert(normalize_position(position));
            }
        }

        let with_sleeper_id: HashSet<_> = by_sleeper.values().cloned().collect();
        let mut index = Self {
            by_sleeper,
            ..Self::default()
        };
        for (gsis_id, facts) in facts {
            let (team, position) = if facts.weekly {
                (
                    unique_team(&facts.weekly_teams),
                    unique_string(&facts.weekly_positions),
                )
            } else {
                (
                    unique_team(&facts.global_teams),
                    unique_string(&facts.global_positions),
                )
            };
            let record = IdentityRecord {
                gsis_id: gsis_id.clone(),
                team: team.and_then(|team| team.parse().ok()),
                position,
                espn_ids: facts.espn_ids,
                has_sleeper_id: with_sleeper_id.contains(&gsis_id),
                normalized_names: facts.names,
            };
            for espn_id in &record.espn_ids {
                index
                    .by_espn
                    .entry(espn_id.clone())
                    .or_default()
                    .insert(gsis_id.clone());
            }
            if let (Some(team), Some(position)) = (&record.team, &record.position) {
                for name in &record.normalized_names {
                    index
                        .by_name
                        .entry((
                            name.clone(),
                            team.as_str().to_owned(),
                            normalize_position(position),
                        ))
                        .or_default()
                        .insert(gsis_id.clone());
                }
            }
            index.by_gsis.insert(gsis_id, record);
        }
        index
    }

    pub(crate) async fn build(
        nfl: &NflData,
        season_week: SeasonWeek,
        teams: &[TeamAbbr],
    ) -> Result<Self, NflDataError> {
        let players = nfl.players().await?;
        let mut rosters = Vec::new();
        let mut seen = BTreeSet::new();
        for team in teams {
            if !seen.insert(team.as_str().to_owned()) {
                continue;
            }
            rosters.extend(nfl.weekly_roster(season_week, team).await?);
        }
        let by_sleeper = player_link::links_by_sleeper(nfl.store.reader()).await?;
        Ok(Self::from_sources(&players, &rosters, by_sleeper))
    }

    pub(crate) fn resolve_player(&self, player: &LivePlayerStats) -> IdentityMatch {
        if let Some(sleeper_id) = &player.sleeper_id
            && let Some(gsis_id) = self.by_sleeper.get(sleeper_id)
        {
            return IdentityMatch::Matched(gsis_id.clone());
        }
        self.resolve(
            player.espn_id.as_ref(),
            player.name.as_deref(),
            player.team.as_ref(),
            player.position.as_deref(),
        )
    }

    fn resolve(
        &self,
        espn_id: Option<&EspnPlayerId>,
        name: Option<&str>,
        team: Option<&TeamAbbr>,
        position: Option<&str>,
    ) -> IdentityMatch {
        let candidates = espn_id.and_then(|id| self.by_espn.get(&id.0)).or_else(|| {
            let (name, team, position) = (name?, team?, position?);
            self.by_name.get(&(
                normalize_name(name),
                team.as_str().to_owned(),
                normalize_position(position),
            ))
        });
        candidates.map_or(IdentityMatch::Unresolved, only_match)
    }

    pub(crate) fn record(&self, gsis_id: &NflPlayerId) -> Option<&IdentityRecord> {
        self.by_gsis.get(gsis_id)
    }

    pub(crate) fn scheduled_team(&self, gsis_id: &NflPlayerId) -> Option<&TeamAbbr> {
        self.record(gsis_id).and_then(|record| record.team.as_ref())
    }

    pub(crate) fn position(&self, gsis_id: &NflPlayerId) -> Option<&str> {
        self.record(gsis_id)
            .and_then(|record| record.position.as_deref())
    }
}

fn only_match(candidates: &BTreeSet<NflPlayerId>) -> IdentityMatch {
    match candidates.first() {
        Some(gsis) if candidates.len() == 1 => IdentityMatch::Matched(gsis.clone()),
        Some(_) => IdentityMatch::Ambiguous(candidates.clone()),
        None => IdentityMatch::Unresolved,
    }
}

#[derive(Default)]
struct IdentityFacts {
    names: BTreeSet<String>,
    espn_ids: BTreeSet<String>,
    global_teams: BTreeSet<String>,
    global_positions: BTreeSet<String>,
    weekly: bool,
    weekly_teams: BTreeSet<String>,
    weekly_positions: BTreeSet<String>,
}

impl IdentityFacts {
    fn add_name(&mut self, name: &str) {
        let normalized = normalize_name(name);
        if !normalized.is_empty() {
            self.names.insert(normalized);
        }
    }

    fn add_espn(&mut self, espn_id: Option<&str>) {
        if let Some(espn_id) = espn_id.filter(|id| !id.is_empty()) {
            self.espn_ids.insert(espn_id.to_owned());
        }
    }

    fn add_global_team(&mut self, team: Option<&TeamAbbr>) {
        if let Some(team) = team {
            self.global_teams.insert(team.as_str().to_owned());
        }
    }

    fn add_global_position(&mut self, position: Option<&str>) {
        if let Some(position) = position {
            self.global_positions.insert(normalize_position(position));
        }
    }
}

fn unique_team(values: &BTreeSet<String>) -> Option<String> {
    (values.len() == 1).then(|| values.iter().next().expect("one team").clone())
}

fn unique_string(values: &BTreeSet<String>) -> Option<String> {
    (values.len() == 1).then(|| values.iter().next().expect("one value").clone())
}

fn normalize_position(position: &str) -> String {
    position.trim().to_ascii_uppercase()
}

pub(crate) fn normalize_name(name: &str) -> String {
    name.to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric() || *c == ' ')
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use time::macros::datetime;

    use super::*;
    use crate::test::factories::game_at;
    use crate::test::test_support::TestNfl;
    use nfl_model::{Season, Week};

    fn player(gsis: &str, espn: Option<&str>, name: &str, team: &str, position: &str) -> Player {
        Player {
            gsis_id: gsis.into(),
            espn_id: espn.map(str::to_owned),
            full_name: name.into(),
            first_name: None,
            last_name: None,
            position: Some(position.into()),
            latest_team: Some(team.parse().unwrap()),
            headshot_url: None,
        }
    }

    fn roster(
        gsis: &str,
        espn: Option<&str>,
        name: &str,
        team: &str,
        position: &str,
    ) -> WeeklyRosterEntry {
        WeeklyRosterEntry {
            season_week: SeasonWeek::new(Season(2025), Week(1)).unwrap(),
            team: team.parse().unwrap(),
            gsis_id: Some(gsis.into()),
            espn_id: espn.map(str::to_owned),
            sleeper_id: None,
            rotowire_id: None,
            full_name: name.into(),
            last_name: None,
            position: Some(position.into()),
        }
    }

    #[test]
    fn exact_espn_id_wins_over_fallback_metadata() {
        let index = LiveIdentityIndex::from_sources(
            &[player("a", Some("e1"), "A Player", "BUF", "RB")],
            &[],
            HashMap::new(),
        );
        assert_eq!(
            index.resolve(
                Some(&EspnPlayerId("e1".into())),
                Some("wrong"),
                Some(&TeamAbbr::BUF),
                Some("RB"),
            ),
            IdentityMatch::Matched(NflPlayerId("a".into()))
        );
    }

    #[test]
    fn a_linked_sleeper_id_names_the_player() {
        let index = LiveIdentityIndex::from_sources(
            &[],
            &[roster("a", None, "A Player", "BUF", "RB")],
            HashMap::from([("s1".into(), NflPlayerId("a".into()))]),
        );
        let row = |sleeper_id: &str| LivePlayerStats {
            sleeper_id: Some(sleeper_id.into()),
            name: Some("Al Player".into()),
            team: Some(TeamAbbr::BUF),
            position: Some("RB".into()),
            ..LivePlayerStats::default()
        };
        assert_eq!(
            index.resolve_player(&row("s1")),
            IdentityMatch::Matched(NflPlayerId("a".into()))
        );
        assert_eq!(index.resolve_player(&row("s2")), IdentityMatch::Unresolved);
    }

    #[test]
    fn fallback_requires_name_team_and_position() {
        let index = LiveIdentityIndex::from_sources(
            &[],
            &[roster("a", None, "A Player", "LAR", "RB")],
            HashMap::new(),
        );
        assert_eq!(
            index.resolve(None, Some("A Player"), Some(&TeamAbbr::LA), Some("RB"),),
            IdentityMatch::Matched(NflPlayerId("a".into()))
        );
        assert_eq!(
            index.resolve(None, Some("A Player"), Some(&TeamAbbr::LA), None,),
            IdentityMatch::Unresolved
        );
    }
    #[test]
    fn weekly_attributes_override_global_attributes_and_keep_both_names() {
        let index = LiveIdentityIndex::from_sources(
            &[player("a", None, "Global Name", "BUF", "RB")],
            &[roster("a", None, "Weekly Name", "KC", "WR")],
            HashMap::new(),
        );
        assert_eq!(
            index.scheduled_team(&NflPlayerId("a".into())),
            Some(&TeamAbbr::KC)
        );
        assert_eq!(index.position(&NflPlayerId("a".into())), Some("WR"));
        assert_eq!(
            index.resolve(None, Some("Global Name"), Some(&TeamAbbr::KC), Some("WR"),),
            IdentityMatch::Matched(NflPlayerId("a".into()))
        );
        assert_eq!(
            index.resolve(None, Some("Weekly Name"), Some(&TeamAbbr::KC), Some("WR"),),
            IdentityMatch::Matched(NflPlayerId("a".into()))
        );
        assert_eq!(
            index.resolve(None, Some("Global Name"), Some(&TeamAbbr::BUF), Some("RB"),),
            IdentityMatch::Unresolved
        );
    }

    #[test]
    fn duplicate_weekly_records_do_not_create_ambiguity() {
        let rows = vec![
            roster("a", None, "A Player", "KC", "RB"),
            roster("a", None, "A Player", "KC", "RB"),
        ];
        let index = LiveIdentityIndex::from_sources(&[], &rows, HashMap::new());
        assert_eq!(
            index.resolve(None, Some("A Player"), Some(&TeamAbbr::KC), Some("RB"),),
            IdentityMatch::Matched(NflPlayerId("a".into()))
        );
    }

    #[test]
    fn conflicting_weekly_attributes_are_order_independent_and_unusable() {
        let first = vec![
            roster("a", None, "A Player", "KC", "RB"),
            roster("a", None, "A Player", "BUF", "WR"),
        ];
        let second = first.iter().rev().cloned().collect::<Vec<_>>();
        for rows in [first, second] {
            let index = LiveIdentityIndex::from_sources(&[], &rows, HashMap::new());
            assert_eq!(index.scheduled_team(&NflPlayerId("a".into())), None);
            assert_eq!(index.position(&NflPlayerId("a".into())), None);
            assert_eq!(
                index.resolve(None, Some("A Player"), Some(&TeamAbbr::KC), Some("RB"),),
                IdentityMatch::Unresolved
            );
        }

        let conflicting_positions = vec![
            roster("b", None, "B Player", "KC", "RB"),
            roster("b", None, "B Player", "KC", "WR"),
        ];
        let index = LiveIdentityIndex::from_sources(&[], &conflicting_positions, HashMap::new());
        assert_eq!(
            index.scheduled_team(&NflPlayerId("b".into())),
            Some(&TeamAbbr::KC)
        );
        assert_eq!(index.position(&NflPlayerId("b".into())), None);
    }

    #[test]
    fn conflicting_exact_ids_stay_ambiguous_even_with_a_unique_fallback() {
        let players = vec![
            player("a", Some("e1"), "A Player", "BUF", "RB"),
            player("b", Some("e1"), "B Player", "KC", "RB"),
        ];
        let expected = IdentityMatch::Ambiguous(BTreeSet::from([
            NflPlayerId("a".into()),
            NflPlayerId("b".into()),
        ]));
        for source in [players.clone(), players.into_iter().rev().collect()] {
            let index = LiveIdentityIndex::from_sources(&source, &[], HashMap::new());
            assert_eq!(
                index.resolve(
                    Some(&EspnPlayerId("e1".into())),
                    Some("A Player"),
                    Some(&TeamAbbr::BUF),
                    Some("RB"),
                ),
                expected
            );
        }
    }

    /// A middle-of-season trade means one week's index must never answer for
    /// another week: the same player resolves to the team he was on then.
    #[tokio::test]
    async fn season_week_build_scopes_identity_to_its_own_week() {
        let nfl = TestNfl::new(Season(2025)).await;
        let thielen = |team: &str, week: u8| WeeklyRosterEntry {
            season_week: SeasonWeek::new(Season(2025), Week(week)).expect("valid fixture week"),
            team: team.parse().unwrap(),
            gsis_id: Some("00-0030035".into()),
            espn_id: None,
            sleeper_id: None,
            rotowire_id: None,
            full_name: "Adam Thielen".into(),
            last_name: Some("Thielen".into()),
            position: Some("WR".into()),
        };
        nfl.import(
            &[],
            &[game_at(
                "2025_13_BUF_KC",
                13,
                datetime!(2025-11-30 18:00 UTC),
            )],
        )
        .await;
        nfl.import_rosters(&[thielen("MIN", 13), thielen("PIT", 14)])
            .await;

        let gsis = NflPlayerId("00-0030035".into());
        let teams = [TeamAbbr::MIN, TeamAbbr::PIT];
        let earlier = LiveIdentityIndex::build(
            &nfl,
            SeasonWeek::new(Season(2025), Week(13)).expect("valid fixture week"),
            &teams,
        )
        .await
        .expect("build week 13");
        let later = LiveIdentityIndex::build(
            &nfl,
            SeasonWeek::new(Season(2025), Week(14)).expect("valid fixture week"),
            &teams,
        )
        .await
        .expect("build week 14");

        assert_eq!(earlier.scheduled_team(&gsis), Some(&TeamAbbr::MIN));
        assert_eq!(later.scheduled_team(&gsis), Some(&TeamAbbr::PIT));
    }
}
