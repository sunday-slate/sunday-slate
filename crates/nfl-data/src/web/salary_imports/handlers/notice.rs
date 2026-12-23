use askama::Template;
use axum::http::StatusCode;
use axum::response::{Html, IntoResponse, Response};

use crate::web::salary_imports::SalaryAdminError;

#[derive(Template)]
#[template(
    path = "admin/salary_imports/notice.html",
    config = "src/web/askama.toml"
)]
pub(super) struct Notice {
    pub(super) heading: &'static str,
    pub(super) message: String,
    pub(super) link_href: String,
    pub(super) link_label: &'static str,
}

impl Notice {
    pub(super) fn respond(self, status: StatusCode) -> Result<Response, SalaryAdminError> {
        Ok((status, Html(self.render()?)).into_response())
    }
}
