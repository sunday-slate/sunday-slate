//! ESPN's unofficial API. The player overview has RotoWire's latest note and recent
//! stories; nothing there is guaranteed, so every field is optional.

mod fantasy;
mod injuries;
mod live;

pub(crate) use injuries::InjuryNote;
pub use live::ImpliedTotals;

use std::time::Duration;

use nfl_model::{InjuryReport, ProjectionReport, Season, SeasonWeek, Week};
use serde::Deserialize;
use tank01_data::LiveProviderError;
use time::format_description::well_known::Rfc3339;
use time::macros::format_description;
use time::{OffsetDateTime, PrimitiveDateTime, UtcOffset};

/// How often ESPN is polled outside games.
pub(crate) const ESPN_POLL_INTERVAL: Duration = Duration::from_secs(30 * 60);

#[derive(Debug, Clone)]
pub struct EspnConfig {
    pub api_base: String,
    pub fantasy_api_base: String,
    /// How often games in progress are polled, also when Sleeper has the stats.
    pub poll_interval: Duration,
}

impl Default for EspnConfig {
    fn default() -> Self {
        Self {
            api_base: "https://site.web.api.espn.com".into(),
            fantasy_api_base: "https://lm-api-reads.fantasy.espn.com".into(),
            poll_interval: Duration::from_secs(20),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct RotowireNote {
    pub headline: String,
    pub published: Option<OffsetDateTime>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PlayerNews {
    pub title: String,
    pub description: Option<String>,
    /// An absolute https URL.
    pub link: String,
    pub published: OffsetDateTime,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct PlayerOverview {
    pub(crate) rotowire: Option<RotowireNote>,
    /// Newest first, off-topic stories included.
    pub(crate) news: Vec<PlayerNews>,
}

#[derive(Clone)]
pub(crate) struct EspnClient {
    http: reqwest::Client,
    config: EspnConfig,
}

impl EspnClient {
    pub(crate) fn poll_interval(&self) -> Duration {
        self.config.poll_interval
    }

    pub(crate) fn new(config: EspnConfig) -> Result<Self, reqwest::Error> {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(10))
            .build()?;
        Ok(Self { http, config })
    }

    pub(crate) async fn player_overview(
        &self,
        espn_id: &str,
    ) -> Result<PlayerOverview, reqwest::Error> {
        let url = format!(
            "{}/apis/common/v3/sports/football/nfl/athletes/{}/overview",
            self.config.api_base.trim_end_matches('/'),
            urlencoding::encode(espn_id)
        );
        let raw: RawOverview = self
            .http
            .get(url)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        Ok(raw.into())
    }

    /// ESPN has these for the regular season only.
    pub(crate) async fn weekly_projections(
        &self,
        week: SeasonWeek,
    ) -> Result<ProjectionReport, LiveProviderError> {
        let players = self.fantasy_players(week).await.map_err(provider_error)?;
        Ok(fantasy::projections(&players, week))
    }

    pub(crate) async fn current_injuries(
        &self,
        season: Season,
    ) -> Result<InjuryReport, LiveProviderError> {
        // Every week's answer has the current injuries.
        let week = SeasonWeek {
            season,
            week: Week(1),
        };
        let players = self.fantasy_players(week).await.map_err(provider_error)?;
        Ok(fantasy::injuries(&players))
    }
}

fn provider_error(error: reqwest::Error) -> LiveProviderError {
    let message = error.to_string();
    match error.status() {
        Some(status) => LiveProviderError::Http {
            status: status.as_u16(),
            message,
        },
        None if error.is_decode() => LiveProviderError::Json { message },
        None => LiveProviderError::Transport { message },
    }
}

#[derive(Deserialize)]
struct RawOverview {
    rotowire: Option<RawNote>,
    #[serde(default)]
    news: Vec<RawStory>,
}

#[derive(Deserialize)]
struct RawNote {
    headline: Option<String>,
    published: Option<String>,
}

#[derive(Deserialize)]
struct RawStory {
    headline: Option<String>,
    description: Option<String>,
    #[serde(rename = "lastModified")]
    last_modified: Option<String>,
    links: Option<RawLinks>,
}

#[derive(Deserialize)]
struct RawLinks {
    web: Option<RawLink>,
}

#[derive(Deserialize)]
struct RawLink {
    href: Option<String>,
}

impl From<RawOverview> for PlayerOverview {
    fn from(raw: RawOverview) -> Self {
        let rotowire = raw.rotowire.and_then(|note| {
            Some(RotowireNote {
                headline: non_blank(note.headline)?,
                published: note.published.as_deref().and_then(parse_note_date),
            })
        });
        let mut news: Vec<PlayerNews> = raw.news.into_iter().filter_map(story).collect();
        news.sort_by_key(|story| std::cmp::Reverse(story.published));
        Self { rotowire, news }
    }
}

fn story(raw: RawStory) -> Option<PlayerNews> {
    Some(PlayerNews {
        title: non_blank(raw.headline)?,
        description: non_blank(raw.description),
        // The page renders links as anchors; anything else could be a script URL.
        link: raw
            .links?
            .web?
            .href
            .filter(|href| href.starts_with("https://"))?,
        published: OffsetDateTime::parse(&raw.last_modified?, &Rfc3339).ok()?,
    })
}

/// ESPN writes some apostrophes as HTML.
fn decode_apostrophes(text: &str) -> String {
    text.replace("&#39;", "'")
}

fn non_blank(text: Option<String>) -> Option<String> {
    text.map(|text| decode_apostrophes(text.trim()))
        .filter(|text| !text.is_empty())
}

/// `"Sun Dec 13 15:36:45 PST 2026"`.
fn parse_note_date(text: &str) -> Option<OffsetDateTime> {
    let [_, month, day, clock, zone, year] = text.split_whitespace().collect::<Vec<_>>()[..] else {
        return None;
    };
    let hours = match zone {
        "PST" => -8,
        "PDT" => -7,
        "UTC" | "GMT" => 0,
        _ => return None,
    };
    let local = PrimitiveDateTime::parse(
        &format!("{month} {day} {clock} {year}"),
        format_description!(
            "[month repr:short] [day padding:none] [hour]:[minute]:[second] [year]"
        ),
    )
    .ok()?;
    Some(local.assume_offset(UtcOffset::from_hms(hours, 0, 0).ok()?))
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use time::macros::datetime;

    use super::*;

    #[test]
    fn reads_the_note_and_sorts_usable_stories_newest_first() {
        let story = |headline: &str, modified: &str, href: &str| {
            json!({
                "headline": headline,
                "lastModified": modified,
                "links": {"web": {"href": href}}
            })
        };
        let raw: RawOverview = serde_json::from_value(json!({
            "rotowire": {
                "headline": "Hubbard carried the ball 31 times.",
                "story": "Analysis we do not republish.",
                "published": "Sun Dec 13 15:36:45 PST 2026"
            },
            "news": [
                story("Older", "2026-12-01T13:17:21.000+00:00", "https://www.espn.com/a"),
                story("Script", "2026-12-02T13:17:21.000+00:00", "javascript:alert(1)"),
                story("Undated", "", "https://www.espn.com/b"),
                story("Newer", "2026-12-14T17:31:25.000+00:00", "https://www.espn.com/c")
            ]
        }))
        .unwrap();

        let overview = PlayerOverview::from(raw);

        assert_eq!(
            overview.rotowire,
            Some(RotowireNote {
                headline: "Hubbard carried the ball 31 times.".into(),
                published: Some(datetime!(2026-12-13 23:36:45 UTC)),
            })
        );
        let titles: Vec<_> = overview.news.iter().map(|story| &story.title).collect();
        assert_eq!(titles, ["Newer", "Older"]);
    }
}
