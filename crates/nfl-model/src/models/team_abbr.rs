use std::fmt::{Display, Formatter};

/// An NFL team identified by its canonical abbreviation.
///
/// String parsing is ASCII case-insensitive. `JAC` is accepted as an alias for
/// [`JAX`](Self::JAX), and `LAR` as an alias for [`LA`](Self::LA). Serde deserialization also
/// accepts these uppercase aliases.
///
/// [`as_str`](Self::as_str), display formatting, Serde serialization, and SQLx storage use
/// canonical uppercase abbreviations, including `JAX` for Jacksonville and `LA` for the Rams.
///
/// # Examples
///
/// ```
/// use nfl_model::TeamAbbr;
///
/// let team: TeamAbbr = "lar".parse()?;
/// assert_eq!(team, TeamAbbr::LA);
/// assert_eq!(team.as_str(), "LA");
/// assert_eq!(team.to_string(), "LA");
/// # Ok::<(), strum::ParseError>(())
/// ```
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    serde::Serialize,
    serde::Deserialize,
    sqlx::Type,
    strum::AsRefStr,
    strum::EnumString,
)]
#[allow(non_camel_case_types)]
#[serde(rename_all = "UPPERCASE")]
#[sqlx(type_name = "TEXT", rename_all = "UPPERCASE")]
#[strum(serialize_all = "UPPERCASE", ascii_case_insensitive)]
pub enum TeamAbbr {
    /// Arizona Cardinals.
    ARI,
    /// Atlanta Falcons.
    ATL,
    /// Baltimore Ravens.
    BAL,
    /// Buffalo Bills.
    BUF,
    /// Carolina Panthers.
    CAR,
    /// Chicago Bears.
    CHI,
    /// Cincinnati Bengals.
    CIN,
    /// Cleveland Browns.
    CLE,
    /// Dallas Cowboys.
    DAL,
    /// Denver Broncos.
    DEN,
    /// Detroit Lions.
    DET,
    /// Green Bay Packers.
    GB,
    /// Houston Texans.
    HOU,
    /// Indianapolis Colts.
    IND,
    /// Jacksonville Jaguars; also accepts `JAC` when parsing.
    #[serde(alias = "JAC")]
    #[strum(serialize = "JAX", serialize = "JAC")]
    JAX,
    /// Kansas City Chiefs.
    KC,
    /// Los Angeles Chargers.
    LAC,
    /// Los Angeles Rams; also accepts `LAR` when parsing.
    #[serde(alias = "LAR")]
    #[strum(serialize = "LA", serialize = "LAR")]
    LA,
    /// Las Vegas Raiders.
    LV,
    /// Miami Dolphins.
    MIA,
    /// Minnesota Vikings.
    MIN,
    /// New England Patriots.
    NE,
    /// New Orleans Saints.
    NO,
    /// New York Giants.
    NYG,
    /// New York Jets.
    NYJ,
    /// Philadelphia Eagles.
    PHI,
    /// Pittsburgh Steelers.
    PIT,
    /// Seattle Seahawks.
    SEA,
    /// San Francisco 49ers.
    SF,
    /// Tampa Bay Buccaneers.
    TB,
    /// Tennessee Titans.
    TEN,
    /// Washington Commanders.
    WAS,
}

impl TeamAbbr {
    /// Return the canonical uppercase abbreviation, using `JAX` for Jacksonville and `LA`
    /// for the Rams regardless of the alias used when parsing.
    pub fn as_str(&self) -> &str {
        match self {
            Self::JAX => "JAX",
            Self::LA => "LA",
            _ => self.as_ref(),
        }
    }

    /// City and nickname, like `"Kansas City Chiefs"`.
    pub fn full_name(&self) -> &'static str {
        match self {
            Self::ARI => "Arizona Cardinals",
            Self::ATL => "Atlanta Falcons",
            Self::BAL => "Baltimore Ravens",
            Self::BUF => "Buffalo Bills",
            Self::CAR => "Carolina Panthers",
            Self::CHI => "Chicago Bears",
            Self::CIN => "Cincinnati Bengals",
            Self::CLE => "Cleveland Browns",
            Self::DAL => "Dallas Cowboys",
            Self::DEN => "Denver Broncos",
            Self::DET => "Detroit Lions",
            Self::GB => "Green Bay Packers",
            Self::HOU => "Houston Texans",
            Self::IND => "Indianapolis Colts",
            Self::JAX => "Jacksonville Jaguars",
            Self::KC => "Kansas City Chiefs",
            Self::LAC => "Los Angeles Chargers",
            Self::LA => "Los Angeles Rams",
            Self::LV => "Las Vegas Raiders",
            Self::MIA => "Miami Dolphins",
            Self::MIN => "Minnesota Vikings",
            Self::NE => "New England Patriots",
            Self::NO => "New Orleans Saints",
            Self::NYG => "New York Giants",
            Self::NYJ => "New York Jets",
            Self::PHI => "Philadelphia Eagles",
            Self::PIT => "Pittsburgh Steelers",
            Self::SEA => "Seattle Seahawks",
            Self::SF => "San Francisco 49ers",
            Self::TB => "Tampa Bay Buccaneers",
            Self::TEN => "Tennessee Titans",
            Self::WAS => "Washington Commanders",
        }
    }

    /// `"Chiefs"`.
    pub fn nickname(&self) -> &'static str {
        let name = self.full_name();
        name.rsplit(' ').next().unwrap_or(name)
    }
}

impl Display for TeamAbbr {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::TeamAbbr;

    #[test]
    fn parses_legacy_abbreviations_to_canonical_variants() {
        assert_eq!("JAC".parse(), Ok(TeamAbbr::JAX));
        assert_eq!("LAR".parse(), Ok(TeamAbbr::LA));
        assert_eq!(TeamAbbr::JAX.as_str(), "JAX");
        assert_eq!(TeamAbbr::LA.as_str(), "LA");
    }
}
