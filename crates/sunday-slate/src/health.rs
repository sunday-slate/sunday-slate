use std::net::{Ipv4Addr, Ipv6Addr};
use std::time::Duration;

use anyhow::{Context, ensure};
use axum::Router;
use axum::routing::get;

use crate::AppState;

const PROBE_TIMEOUT: Duration = Duration::from_secs(5);

pub fn router() -> Router<AppState> {
    Router::new().route("/healthz", get(|| async { "ok" }))
}

/// Checks that a server listening on `bind_addr` answers `/healthz` with 200.
/// The container image runs this as its health check, since it has no curl.
pub async fn probe(bind_addr: &str) -> anyhow::Result<()> {
    let mut addr = tokio::net::lookup_host(bind_addr)
        .await
        .with_context(|| format!("resolving {bind_addr}"))?
        .next()
        .with_context(|| format!("{bind_addr} resolves to no address"))?;
    if addr.ip().is_unspecified() {
        addr.set_ip(if addr.is_ipv4() {
            Ipv4Addr::LOCALHOST.into()
        } else {
            Ipv6Addr::LOCALHOST.into()
        });
    }
    let status = reqwest::Client::builder()
        .timeout(PROBE_TIMEOUT)
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .build()?
        .get(format!("http://{addr}/healthz"))
        .send()
        .await?
        .status();
    ensure!(
        status == reqwest::StatusCode::OK,
        "/healthz answered {status}"
    );
    Ok(())
}
