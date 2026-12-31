use serde::Deserialize;

use crate::error::NflverseDataError;
use crate::ingest::parse_csv;

/// nflverse snap_counts_{season}.csv columns (subset we map).
#[derive(Debug, Deserialize)]
pub(crate) struct SnapCount {
    pub(crate) game_id: String,
    /// The player's id at Pro Football Reference, the only one in this file.
    #[serde(rename = "pfr_player_id")]
    pub(crate) pfr_id: String,
    /// 0 to 1.
    #[serde(rename = "offense_pct")]
    pub(crate) offense_share: f64,
}

pub(crate) fn parse(asset: &str, bytes: &[u8]) -> Result<Vec<SnapCount>, NflverseDataError> {
    parse_csv(asset, bytes, |row: SnapCount| Ok(Some(row)))
}
