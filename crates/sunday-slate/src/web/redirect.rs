use super::is_htmx;
use axum::http::StatusCode;
use axum::http::request::Parts;
use axum::response::{IntoResponse, Redirect, Response};
use axum_htmx::HxRedirect;

/// `path` when it stays on this site; `//host` and `/\host` would leave it.
pub fn local_path(path: Option<String>) -> Option<String> {
    path.filter(|path| {
        path.starts_with('/')
            && !path.starts_with("//")
            && !path.contains('\\')
            && !path.chars().any(char::is_control)
    })
}

pub fn redirect(htmx: bool, location: impl Into<String>) -> Response {
    let location = location.into();
    if htmx {
        (HxRedirect(location), StatusCode::OK).into_response()
    } else {
        Redirect::to(&location).into_response()
    }
}

pub fn redirect_parts(parts: &Parts, location: &str) -> Response {
    redirect(is_htmx(&parts.headers), location)
}

#[cfg(test)]
mod tests {
    use super::local_path;

    #[test]
    fn local_path_keeps_only_same_site_paths() {
        let path = |value: &str| local_path(Some(value.into()));
        assert_eq!(
            path("/contests/1/draft-entry/QB").as_deref(),
            Some("/contests/1/draft-entry/QB")
        );
        for outside in [
            "//evil.example",
            "https://evil.example",
            "/\\evil.example",
            "",
        ] {
            assert_eq!(path(outside), None, "{outside:?}");
        }
    }
}
