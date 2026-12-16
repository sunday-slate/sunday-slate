//! Response compression for text content, negotiated from `Accept-Encoding`.

use axum::Router;
use axum::http::{Extensions, HeaderMap, StatusCode, Version, header};
use tower_http::compression::{
    CompressionLayer, Predicate,
    predicate::{NotForContentType, SizeAbove},
};

/// Smaller bodies already fit in one packet, so compressing them saves nothing.
const MIN_SIZE: u64 = 1024;

/// Event streams skip brotli: some clients (curl) hold back part of a flushed
/// event until the next one arrives.
pub(crate) fn compress(router: Router) -> Router {
    router
        .layer(
            CompressionLayer::new()
                .no_br()
                .compress_when(is_event_stream),
        )
        .layer(
            CompressionLayer::new().compress_when(
                SizeAbove::new(MIN_SIZE)
                    .and(NotForContentType::SSE)
                    .and(is_text),
            ),
        )
}

fn is_event_stream(_: StatusCode, _: Version, headers: &HeaderMap, _: &Extensions) -> bool {
    media_type(headers) == "text/event-stream"
}

fn is_text(_: StatusCode, _: Version, headers: &HeaderMap, _: &Extensions) -> bool {
    let media_type = media_type(headers);
    media_type.starts_with("text/")
        || media_type.ends_with("+json")
        || matches!(media_type, "application/json" | "image/svg+xml")
}

fn media_type(headers: &HeaderMap) -> &str {
    headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(';').next())
        .unwrap_or_default()
        .trim()
}

#[cfg(test)]
mod tests {
    use std::{convert::Infallible, io::Write, time::Duration};

    use axum::{
        Router,
        body::Body,
        http::{Request, header},
        routing::get,
    };
    use flate2::write::GzDecoder;
    use futures_util::stream;
    use http_body_util::BodyExt;
    use tokio::sync::broadcast;
    use tower::ServiceExt;

    #[tokio::test]
    async fn each_event_is_flushed_while_the_stream_stays_open() {
        let (events, _) = broadcast::channel::<String>(1);
        let subscriptions = events.clone();
        let router = super::compress(Router::new().route(
            "/events",
            get(|| async move {
                let body = stream::unfold(subscriptions.subscribe(), |mut receiver| async move {
                    let event = receiver.recv().await.ok()?;
                    Some((Ok::<_, Infallible>(event), receiver))
                });
                (
                    [(header::CONTENT_TYPE, "text/event-stream")],
                    Body::from_stream(body),
                )
            }),
        ));

        let request = Request::get("/events")
            .header(header::ACCEPT_ENCODING, "gzip, br")
            .body(Body::empty())
            .unwrap();
        let response = router.oneshot(request).await.unwrap();
        assert_eq!(response.headers()[header::CONTENT_ENCODING], "gzip");
        let mut body = response.into_body();
        let mut decoder = GzDecoder::new(Vec::new());

        let rows: String = (0..600)
            .map(|row| format!("data: <li>{row}</li>\n"))
            .collect();
        let mut expected = String::new();
        for event in [
            format!("{rows}\n"),
            ": keep-alive\n\n".to_owned(),
            "data: last\n\n".to_owned(),
        ] {
            expected.push_str(&event);
            events.send(event).unwrap();
            while decoder.get_ref() != expected.as_bytes() {
                let frame = tokio::time::timeout(Duration::from_secs(5), body.frame())
                    .await
                    .expect("event is flushed while the stream is open")
                    .expect("stream stays open")
                    .unwrap();
                decoder.write_all(&frame.into_data().unwrap()).unwrap();
                decoder.flush().unwrap();
            }
        }
    }

    #[tokio::test]
    async fn events_stay_uncompressed_for_a_brotli_only_client() {
        let router = super::compress(Router::new().route(
            "/events",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/event-stream")],
                    "data: one\n\n".repeat(200),
                )
            }),
        ));
        let request = Request::get("/events")
            .header(header::ACCEPT_ENCODING, "br")
            .body(Body::empty())
            .unwrap();
        let response = router.oneshot(request).await.unwrap();
        assert!(!response.headers().contains_key(header::CONTENT_ENCODING));
    }
}
