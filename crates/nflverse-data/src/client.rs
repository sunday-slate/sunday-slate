use std::sync::atomic::{AtomicBool, Ordering};

use serde::Deserialize;

use crate::error::NflverseDataError;

const USER_AGENT: &str = concat!("sunday-slate-nfl-data/", env!("CARGO_PKG_VERSION"));

#[derive(Debug, Deserialize)]
pub(crate) struct Release {
    pub assets: Vec<ReleaseAsset>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct ReleaseAsset {
    pub name: String,
    /// Opaque cache key — compared, never parsed.
    pub updated_at: String,
    pub browser_download_url: String,
}

/// Release listings count against GitHub's unauthenticated limit of 60 API
/// requests per hour per IP address; asset downloads do not. Once GitHub
/// refuses, later listings from the same client fail without asking again.
pub(crate) struct GithubClient {
    http: reqwest::Client,
    api_base: String,
    rate_limited: AtomicBool,
}

impl GithubClient {
    pub(crate) fn new(api_base: String) -> Result<Self, NflverseDataError> {
        let http = reqwest::Client::builder().user_agent(USER_AGENT).build()?;
        Ok(Self {
            http,
            api_base,
            rate_limited: AtomicBool::new(false),
        })
    }

    pub(crate) async fn release(&self, tag: &str) -> Result<Release, NflverseDataError> {
        let url = format!(
            "{}/repos/nflverse/nflverse-data/releases/tags/{tag}",
            self.api_base
        );
        if self.rate_limited.load(Ordering::Relaxed) {
            return Err(NflverseDataError::RateLimited);
        }
        let resp = self.http.get(&url).send().await?;
        let status = resp.status().as_u16();
        if status == 403 || status == 429 {
            let flagged = rate_limit_headers(&resp);
            let body = resp.text().await.unwrap_or_default();
            if status == 429 || flagged || body.contains("rate limit") {
                self.rate_limited.store(true, Ordering::Relaxed);
                return Err(NflverseDataError::RateLimited);
            }
            return Err(NflverseDataError::GitHubApi { status, url });
        }
        if !resp.status().is_success() {
            return Err(NflverseDataError::GitHubApi { status, url });
        }
        Ok(resp.json().await?)
    }

    pub(crate) async fn download(&self, url: &str) -> Result<Vec<u8>, NflverseDataError> {
        let resp = self.http.get(url).send().await?;
        if !resp.status().is_success() {
            return Err(NflverseDataError::GitHubApi {
                status: resp.status().as_u16(),
                url: url.to_string(),
            });
        }
        Ok(resp.bytes().await?.to_vec())
    }
}

/// GitHub marks the primary limit with no requests remaining and a secondary
/// limit with `retry-after` or only a "secondary rate limit" message.
fn rate_limit_headers(resp: &reqwest::Response) -> bool {
    let headers = resp.headers();
    headers
        .get("x-ratelimit-remaining")
        .is_some_and(|remaining| remaining == "0")
        || headers.contains_key("retry-after")
}

#[cfg(test)]
mod tests {
    use wiremock::matchers::{header_exists, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;

    #[tokio::test]
    async fn release_fetches_and_parses_assets() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path(
                "/repos/nflverse/nflverse-data/releases/tags/schedules",
            ))
            .and(header_exists("user-agent"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "assets": [{
                    "name": "games.csv",
                    "updated_at": "2026-06-30T10:36:16Z",
                    "browser_download_url": "https://example.invalid/games.csv"
                }]
            })))
            .mount(&server)
            .await;

        let client = GithubClient::new(server.uri()).unwrap();
        let release = client.release("schedules").await.unwrap();

        assert_eq!(release.assets.len(), 1);
        assert_eq!(release.assets[0].name, "games.csv");
        assert_eq!(release.assets[0].updated_at, "2026-06-30T10:36:16Z");
    }

    #[tokio::test]
    async fn primary_and_secondary_rate_limits_are_reported_and_stick() {
        for limited in [
            ResponseTemplate::new(403).insert_header("x-ratelimit-remaining", "0"),
            ResponseTemplate::new(403).insert_header("retry-after", "60"),
            ResponseTemplate::new(429),
            ResponseTemplate::new(403).set_body_json(serde_json::json!({
                "message": "You have exceeded a secondary rate limit."
            })),
        ] {
            let server = MockServer::start().await;
            Mock::given(method("GET"))
                .respond_with(limited)
                .expect(1)
                .mount(&server)
                .await;

            let client = GithubClient::new(server.uri()).unwrap();
            for tag in ["players", "schedules"] {
                let err = client.release(tag).await.unwrap_err();
                assert!(matches!(err, NflverseDataError::RateLimited));
            }
        }
    }

    #[tokio::test]
    async fn non_success_status_is_an_error() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/repos/nflverse/nflverse-data/releases/tags/rosters"))
            .respond_with(ResponseTemplate::new(403))
            .mount(&server)
            .await;

        let client = GithubClient::new(server.uri()).unwrap();
        let err = client.release("rosters").await.unwrap_err();
        assert!(matches!(
            err,
            NflverseDataError::GitHubApi { status: 403, .. }
        ));
    }

    #[tokio::test]
    async fn download_returns_bytes() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/download/games.csv"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(b"a,b\n1,2\n".to_vec()))
            .mount(&server)
            .await;

        let client = GithubClient::new(server.uri()).unwrap();
        let bytes = client
            .download(&format!("{}/download/games.csv", server.uri()))
            .await
            .unwrap();
        assert_eq!(bytes, b"a,b\n1,2\n");
    }
}
