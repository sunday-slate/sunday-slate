use nfl_model::TeamAbbr;

/// A team color dark enough for white text (at least 4.5:1), so some teams get
/// a shade darker than, or the second of, their official colors.
pub fn background(team: TeamAbbr) -> &'static str {
    match team {
        TeamAbbr::ARI => "#97233F",
        TeamAbbr::ATL => "#A71930",
        TeamAbbr::BAL => "#241773",
        TeamAbbr::BUF => "#00338D",
        TeamAbbr::CAR => "#006396",
        TeamAbbr::CHI => "#0B162A",
        TeamAbbr::CIN => "#B83A06",
        TeamAbbr::CLE => "#311D00",
        TeamAbbr::DAL => "#041E42",
        TeamAbbr::DEN => "#002244",
        TeamAbbr::DET => "#005A8B",
        TeamAbbr::GB => "#203731",
        TeamAbbr::HOU => "#03202F",
        TeamAbbr::IND => "#002C5F",
        TeamAbbr::JAX => "#006778",
        TeamAbbr::KC => "#B5121B",
        TeamAbbr::LAC => "#002A5E",
        TeamAbbr::LA => "#003594",
        TeamAbbr::LV => "#1C1C1C",
        TeamAbbr::MIA => "#005778",
        TeamAbbr::MIN => "#4F2683",
        TeamAbbr::NE => "#002244",
        TeamAbbr::NO => "#2B2519",
        TeamAbbr::NYG => "#0B2265",
        TeamAbbr::NYJ => "#125740",
        TeamAbbr::PHI => "#004C54",
        TeamAbbr::PIT => "#101820",
        TeamAbbr::SEA => "#002244",
        TeamAbbr::SF => "#AA0000",
        TeamAbbr::TB => "#A71515",
        TeamAbbr::TEN => "#0C2340",
        TeamAbbr::WAS => "#5A1414",
    }
}
