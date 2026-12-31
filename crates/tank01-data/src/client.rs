use std::time::Instant;

use reqwest::Url;
use serde_json::Value;

use crate::config::Tank01Config;
use crate::error::LiveProviderError;

#[derive(Debug, thiserror::Error)]
pub enum Tank01ClientError {
    #[error("invalid Tank01 configuration: {0}")]
    Configuration(String),
    #[error("failed to build Tank01 HTTP client: {0}")]
    HttpClient(#[source] reqwest::Error),
}

#[derive(Clone)]
pub struct Tank01Client {
    http: reqwest::Client,
    config: Tank01Config,
}

impl std::fmt::Debug for Tank01Client {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Tank01Client")
            .field("http", &self.http)
            .field("config", &self.config)
            .finish()
    }
}

impl Tank01Client {
    pub fn new(config: Tank01Config) -> Result<Self, Tank01ClientError> {
        if config.api_key.expose().is_empty() {
            return Err(Tank01ClientError::Configuration(
                "API key must not be empty".into(),
            ));
        }
        if config.rapidapi_host.is_empty() {
            return Err(Tank01ClientError::Configuration(
                "RapidAPI host must not be empty".into(),
            ));
        }
        if config.timeout.is_zero() {
            return Err(Tank01ClientError::Configuration(
                "timeout must be greater than zero".into(),
            ));
        }
        let base_url = Url::parse(&config.api_base_url).map_err(|error| {
            Tank01ClientError::Configuration(format!("invalid API base URL: {error}"))
        })?;
        if base_url.host_str().is_none() || !matches!(base_url.scheme(), "http" | "https") {
            return Err(Tank01ClientError::Configuration(
                "API base URL must be an HTTP(S) URL with a host".into(),
            ));
        }

        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(config.timeout)
            .build()
            .map_err(Tank01ClientError::HttpClient)?;
        Ok(Self { http, config })
    }

    pub(crate) async fn get(
        &self,
        endpoint: &str,
        query: &[(&str, &str)],
    ) -> Result<Value, LiveProviderError> {
        let started = Instant::now();
        let response = self
            .http
            .get(format!(
                "{}/{endpoint}",
                self.config.api_base_url.trim_end_matches('/')
            ))
            .query(query)
            .header("x-rapidapi-key", self.config.api_key.expose())
            .header("x-rapidapi-host", &self.config.rapidapi_host)
            .send()
            .await
            .map_err(transport_error)?;
        let status = response.status();
        let body = response.text().await.map_err(transport_error)?;
        tracing::debug!(
            endpoint,
            status = status.as_u16(),
            elapsed_ms = started.elapsed().as_millis() as u64,
            "tank01 request"
        );
        // Errors are logged with the body.
        let body = body.replace(self.config.api_key.expose(), "[redacted]");
        if !status.is_success() {
            return Err(LiveProviderError::Http {
                status: status.as_u16(),
                message: body,
            });
        }
        serde_json::from_str(&body).map_err(|_| LiveProviderError::Json {
            message: format!("invalid JSON body: {body}"),
        })
    }
}

fn transport_error(error: reqwest::Error) -> LiveProviderError {
    LiveProviderError::Transport {
        message: error.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use utils::Secret;
    use wiremock::matchers::{header, method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;

    async fn answer(server: &MockServer) -> Result<Value, LiveProviderError> {
        Tank01Client::new(
            Tank01Config::new(Secret::new("secret-key"))
                .with_base_url(server.uri())
                .with_rapidapi_host("mock.rapidapi.example"),
        )
        .unwrap()
        .get("getNFLProjections", &[("week", "19")])
        .await
    }

    #[tokio::test]
    async fn sends_the_query_and_rapidapi_headers() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/getNFLProjections"))
            .and(query_param("week", "19"))
            .and(header("x-rapidapi-key", "secret-key"))
            .and(header("x-rapidapi-host", "mock.rapidapi.example"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"body": {}})))
            .mount(&server)
            .await;

        assert_eq!(answer(&server).await, Ok(serde_json::json!({"body": {}})));
    }

    #[tokio::test]
    async fn failures_keep_the_body_without_the_key() {
        for (status, body, expected) in [
            (
                429,
                "rate limited for secret-key",
                LiveProviderError::Http {
                    status: 429,
                    message: "rate limited for [redacted]".into(),
                },
            ),
            (
                200,
                "{not-json secret-key",
                LiveProviderError::Json {
                    message: "invalid JSON body: {not-json [redacted]".into(),
                },
            ),
        ] {
            let server = MockServer::start().await;
            Mock::given(method("GET"))
                .respond_with(ResponseTemplate::new(status).set_body_string(body))
                .mount(&server)
                .await;

            assert_eq!(answer(&server).await, Err(expected));
        }
    }

    #[tokio::test]
    async fn does_not_follow_redirects() {
        let target = MockServer::start().await;
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(302).insert_header("location", target.uri()))
            .mount(&server)
            .await;

        assert!(matches!(
            answer(&server).await,
            Err(LiveProviderError::Http { status: 302, .. })
        ));
    }

    #[test]
    fn rejects_invalid_configuration_at_client_construction() {
        let empty_key = Tank01Config::new(Secret::new(""));
        assert!(matches!(
            Tank01Client::new(empty_key),
            Err(Tank01ClientError::Configuration(_))
        ));
        let invalid_url = Tank01Config::new(Secret::new("key")).with_base_url("not a url");
        assert!(matches!(
            Tank01Client::new(invalid_url),
            Err(Tank01ClientError::Configuration(_))
        ));
        let empty_host = Tank01Config::new(Secret::new("key")).with_rapidapi_host("");
        assert!(matches!(
            Tank01Client::new(empty_host),
            Err(Tank01ClientError::Configuration(_))
        ));
        let zero_timeout = Tank01Config::new(Secret::new("key")).with_timeout(Duration::ZERO);
        assert!(matches!(
            Tank01Client::new(zero_timeout),
            Err(Tank01ClientError::Configuration(_))
        ));
    }
}
