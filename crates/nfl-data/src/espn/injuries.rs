//! ESPN's list of injury notes. It also has a note on the last game of most healthy players.

use std::collections::HashMap;

use serde::Deserialize;
use time::Date;
use time::macros::format_description;

use super::{EspnClient, non_blank};

#[derive(Deserialize)]
struct Response {
    injuries: Vec<Team>,
}

#[derive(Deserialize)]
struct Team {
    injuries: Vec<Injury>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Injury {
    status: String,
    short_comment: Option<String>,
    details: Option<Details>,
    athlete: Athlete,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Details {
    return_date: Option<String>,
}

#[derive(Deserialize)]
struct Athlete {
    #[serde(default)]
    links: Vec<Link>,
}

#[derive(Deserialize)]
struct Link {
    href: String,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct InjuryNote {
    pub(crate) note: Option<String>,
    /// The day the player is expected back.
    pub(crate) return_date: Option<Date>,
}

impl EspnClient {
    /// By ESPN id.
    pub(crate) async fn injury_notes(&self) -> Result<HashMap<String, InjuryNote>, reqwest::Error> {
        let url = format!(
            "{}/apis/site/v2/sports/football/nfl/injuries",
            self.config.api_base.trim_end_matches('/'),
        );
        let response: Response = self
            .http
            .get(url)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        Ok(response
            .injuries
            .into_iter()
            .flat_map(|team| team.injuries)
            .filter(|injury| injury.status != "Active")
            .filter_map(|injury| Some((injury.athlete.espn_id()?, injury.into())))
            .collect())
    }
}

impl Athlete {
    /// The list has the id only in links like `"https://www.espn.com/nfl/player/_/id/4361307/trey-mcbride"`.
    fn espn_id(&self) -> Option<String> {
        let (_, rest) = self.links.first()?.href.split_once("/id/")?;
        rest.split('/').next().map(Into::into)
    }
}

impl From<Injury> for InjuryNote {
    fn from(injury: Injury) -> Self {
        Self {
            // Without a report, ESPN repeats the designation in one word.
            note: non_blank(injury.short_comment).filter(|note| note.contains(' ')),
            return_date: injury
                .details
                .and_then(|details| details.return_date)
                .and_then(|date| {
                    Date::parse(&date, format_description!("[year]-[month]-[day]")).ok()
                }),
        }
    }
}
