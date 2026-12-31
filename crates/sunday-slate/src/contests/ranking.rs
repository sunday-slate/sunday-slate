//! Who wins a contest, and the order of its entries.

use std::cmp::Ordering;

use nfl_data::slates::SlateId;
use nfl_data::{ScoreStatus, Snapshot};
use time::OffsetDateTime;

use crate::contests::view::{EntryRow, WinnerRow};
use crate::entries::{ContestEntry, EntryId, Lineup};
use crate::live::{self, Coverage, LineupScore};
use crate::scoring;
use crate::standings::standings::{self, ScoredFantasyTeam};

/// The winners of a finished contest: every entered team tied at the top
/// score. Empty when no entry scored above zero, which also covers a contest
/// with no entries at all.
pub(super) fn winners(contest: SlateId, teams: &[ScoredFantasyTeam]) -> Vec<WinnerRow> {
    let scored: Vec<(&ScoredFantasyTeam, f64)> = teams
        .iter()
        .filter_map(|t| {
            let (_, points) = t.scores.iter().find(|(cid, _)| *cid == contest)?;
            Some((t, *points))
        })
        .collect();
    let Some(top) = scoring::winning_score(scored.iter().map(|(_, p)| *p)) else {
        return Vec::new();
    };
    scored
        .iter()
        .filter(|(_, p)| scoring::ties(*p, top))
        .map(|(t, p)| WinnerRow {
            name: t.name.clone(),
            owner_name: t.owner_name.clone(),
            points: *p,
        })
        .collect()
}

/// A league fantasy team entered in one contest. `points` is `Some` when the
/// contest's NFL week resolves.
pub struct ContestEntrant {
    pub id: EntryId,
    pub name: String,
    pub owner_name: String,
    pub logo: Option<String>,
    pub points: Option<f64>,
}

pub fn entrants(
    entries: &[ContestEntry],
    points: impl Fn(&Lineup) -> Option<f64>,
) -> Vec<ContestEntrant> {
    entries
        .iter()
        .map(|e| ContestEntrant {
            id: e.id,
            name: e.team_name.clone(),
            owner_name: e.owner_name.clone(),
            logo: e.logo.as_ref().map(|m| m.url()),
            points: points(&e.lineup),
        })
        .collect()
}

/// Rank one contest's entrants. Results show only when every entrant scored
/// and some score beat zero — the gate the contest list applies to its winner
/// column. Otherwise rows keep case-insensitive name order with no rank,
/// points, or winner.
pub fn rank_contest_entries(entrants: Vec<ContestEntrant>) -> Vec<EntryRow> {
    let all_scored = !entrants.is_empty() && entrants.iter().all(|e| e.points.is_some());
    let top = all_scored
        .then(|| scoring::winning_score(entrants.iter().filter_map(|e| e.points)))
        .flatten();

    let mut rows: Vec<EntryRow> = entrants
        .into_iter()
        .map(|e| {
            let has_score = e.points.is_some();
            let points = top.and(e.points);
            let mut row = EntryRow::unscored(e);
            row.points = points;
            row.coverage = if has_score {
                Coverage::Complete
            } else {
                Coverage::Unavailable
            };
            row
        })
        .collect();

    let Some(top) = top else {
        rows.sort_by_key(|r| r.name.to_lowercase());
        return rows;
    };

    // `top` is Some only when every entrant scored, so every row has points.
    let points = |r: &EntryRow| r.points.expect("resolved: every entrant scored");
    rows.sort_by(|a, b| {
        standings::by_points_desc(&points(a), &points(b))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    let ranks = standings::shared_ranks(rows.iter().map(|r| r.points));
    for (r, rank) in rows.iter_mut().zip(ranks) {
        r.rank = rank;
        r.winner = scoring::ties(points(r), top);
    }
    rows
}

/// Rank a contest's entries by their lineup scores. Only official results
/// crown winners; live totals rank as they stand, partial ones included.
pub fn rank_entries(
    entries: &[ContestEntry],
    snapshot: &Snapshot,
    slate: SlateId,
    status: ScoreStatus,
    now: OffsetDateTime,
) -> Vec<EntryRow> {
    let score = |lineup: &Lineup| live::score_lineup(snapshot, slate, lineup, now);
    if status == ScoreStatus::Live {
        let scores: Vec<LineupScore> = entries.iter().map(|entry| score(&entry.lineup)).collect();
        rank_live_entries(entries, &scores)
    } else {
        rank_contest_entries(entrants(entries, |lineup| score(lineup).points))
    }
}

/// Partial totals participate in numeric ordering but never crown a winner.
fn rank_live_entries(entries: &[ContestEntry], scores: &[LineupScore]) -> Vec<EntryRow> {
    let mut rows: Vec<EntryRow> = entries
        .iter()
        .zip(scores)
        .map(|(entry, score)| EntryRow {
            id: entry.id,
            rank: None,
            name: entry.team_name.clone(),
            owner_name: entry.owner_name.clone(),
            logo: entry.logo.as_ref().map(|logo| logo.url()),
            points: score.points,
            coverage: score.coverage,
            winner: false,
            mine: false,
            projected: score.projected,
            original_projected: score.original_projected,
        })
        .collect();
    rows.sort_by(|a, b| {
        match (a.points, b.points) {
            (Some(a), Some(b)) => standings::by_points_desc(&a, &b),
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (None, None) => Ordering::Equal,
        }
        .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    let ranks = standings::shared_ranks(rows.iter().map(|row| row.points));
    for (row, rank) in rows.iter_mut().zip(ranks) {
        row.rank = rank;
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fantasy_teams::FantasyTeamId;
    use nfl_model::{NflPlayerId, TeamAbbr};

    /// `id` is the entry the row must keep as `rank_contest_entries` reorders.
    fn entrant_with_id(id: i64, name: &str, points: Option<f64>) -> ContestEntrant {
        ContestEntrant {
            id: EntryId(id),
            name: name.to_string(),
            owner_name: "Owner".to_string(),
            logo: None,
            points,
        }
    }

    fn entrant(name: &str, points: Option<f64>) -> ContestEntrant {
        entrant_with_id(1, name, points)
    }

    #[test]
    fn resolved_entrants_rank_desc_with_shared_ties_and_winners() {
        let rows = rank_contest_entries(vec![
            entrant("Ccc", Some(10.0)),
            entrant("Aaa", Some(50.0)),
            entrant("Bbb", Some(50.0)),
        ]);
        assert_eq!(rows[0].name, "Aaa");
        assert_eq!(rows[0].rank, Some(1));
        assert!(rows[0].winner);
        assert_eq!(rows[1].name, "Bbb");
        assert_eq!(rows[1].rank, Some(1), "ties share a rank");
        assert!(rows[1].winner, "ties all win");
        assert_eq!(rows[2].rank, Some(3));
        assert!(!rows[2].winner);
        assert_eq!(rows[2].points_str().as_deref(), Some("10.00"));
    }

    #[test]
    fn each_row_keeps_its_own_entry_id_through_the_sort() {
        // The rows come in name order and leave in score order, so a row that
        // kept its neighbour's id would link every reader to the wrong entry.
        let rows = rank_contest_entries(vec![
            entrant_with_id(10, "Ccc", Some(10.0)),
            entrant_with_id(50, "Aaa", Some(50.0)),
            entrant_with_id(30, "Bbb", Some(30.0)),
        ]);
        let pairs: Vec<(&str, EntryId)> = rows.iter().map(|r| (r.name.as_str(), r.id)).collect();
        assert_eq!(
            pairs,
            [
                ("Aaa", EntryId(50)),
                ("Bbb", EntryId(30)),
                ("Ccc", EntryId(10))
            ]
        );
    }

    #[test]
    fn co_winners_survive_a_sub_cent_scoring_difference() {
        // Two lineups whose sums land a bit apart display the same figure, so
        // both must take rank 1 and a trophy.
        let rows = rank_contest_entries(vec![
            entrant("Aaa", Some(50.0)),
            entrant("Bbb", Some(50.0 + 1e-12)),
        ]);
        assert_eq!(rows[0].points_str(), rows[1].points_str());
        assert_eq!(rows[0].rank, Some(1));
        assert_eq!(rows[1].rank, Some(1), "ties share a rank");
        assert!(rows[0].winner && rows[1].winner, "ties all win");
    }

    #[test]
    fn zero_top_score_keeps_the_pre_results_state() {
        // Week stats exist but the slate's games are unplayed: everyone
        // scores 0.0. The gate must hide points, ranks, and winners.
        let rows = rank_contest_entries(vec![
            entrant("Zebra", Some(0.0)),
            entrant("Apple", Some(0.0)),
        ]);
        assert_eq!(rows[0].name, "Apple", "name order pre-results");
        assert_eq!(rows[0].rank, None);
        assert_eq!(rows[0].points, None);
        assert!(!rows[0].winner);
        assert_eq!(rows[0].points_str(), None);
    }

    #[test]
    fn unresolved_week_keeps_name_order_without_points() {
        let rows = rank_contest_entries(vec![entrant("zebra", None), entrant("Apple", None)]);
        assert_eq!(rows[0].name, "Apple", "case-insensitive name order");
        assert_eq!(rows[1].name, "zebra");
        assert!(rows.iter().all(|r| r.rank.is_none() && r.points.is_none()));
    }
    #[test]
    fn provisional_rows_rank_numeric_totals_without_winners() {
        let id = NflPlayerId("a".into());
        let lineup = Lineup {
            qb: id.clone(),
            rb1: id.clone(),
            rb2: id.clone(),
            wr1: id.clone(),
            wr2: id.clone(),
            wr3: id.clone(),
            te: id.clone(),
            flex: id,
            def: TeamAbbr::KC,
        };
        let entry = |id: i64, name: &str| ContestEntry {
            id: EntryId(id),
            fantasy_team: FantasyTeamId(id),
            team_name: name.into(),
            owner_name: format!("Owner {name}"),
            logo: None,
            lineup: lineup.clone(),
        };
        let entries = vec![entry(1, "B"), entry(2, "A")];
        let scores = [
            LineupScore {
                points: Some(20.0),
                coverage: Coverage::Complete,
                minutes_remaining: 0.0,
                projected: Some(20.0),
                original_projected: Some(20.0),
            },
            LineupScore {
                points: Some(30.0),
                coverage: Coverage::Partial,
                minutes_remaining: 120.0,
                projected: Some(55.0),
                original_projected: Some(45.0),
            },
        ];

        let rows = rank_live_entries(&entries, &scores);

        assert_eq!(rows[0].id, EntryId(2));
        assert_eq!(rows[0].projected_str().as_deref(), Some("55.00"));
        assert_eq!(rows[0].projected_tone(), "over");
        assert_eq!(rows[1].projected_tone(), "");
        assert!(rows.iter().all(|row| !row.winner));
        assert!(rows.iter().all(|row| row.rank.is_some()));
    }

    #[test]
    fn no_entrants_is_fine() {
        assert!(rank_contest_entries(vec![]).is_empty());
    }
}
