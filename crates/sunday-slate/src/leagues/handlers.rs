use super::resolve::{set_active, usable_league};
use crate::auth::{AdminUser, Commissioner, CurrentUser};
use crate::chrome::Chrome;
use crate::leagues::{CurrentLeague, store as leagues};
use crate::validation::{normalize_name, valid_name_chars};
use crate::web::{FormErrors, FormInput, Valid, redirect};
use crate::{AppError, AppState, form_view};
use askama::Template;
use axum::Form;
use axum::extract::State;
use axum::response::{Html, IntoResponse, Response};
use axum_htmx::HxRequest;
use axum_messages::Messages;
use garde::Validate;
use serde::Deserialize;
use tower_sessions::Session;

#[derive(Template, Default)]
#[template(path = "leagues/new.html", blocks = ["form"])]
pub struct NewLeagueTemplate {
    errors: FormErrors,
    name: String,
}

form_view!(NewLeagueTemplate);

#[derive(Deserialize, Validate)]
pub struct LeagueInput {
    #[garde(length(min = 1, max = 80), custom(valid_name_chars))]
    name: String,
}

impl FormInput for LeagueInput {
    type View = NewLeagueTemplate;
    type Ctx = ();

    fn normalize(&mut self) {
        self.name = normalize_name(&self.name);
    }

    fn to_view(&self, (): (), errors: FormErrors) -> Self::View {
        NewLeagueTemplate {
            errors,
            name: self.name.clone(),
        }
    }
}

pub async fn new(_: AdminUser) -> Result<impl IntoResponse, AppError> {
    Ok(Html(NewLeagueTemplate::default().render()?).into_response())
}

pub async fn create(
    _: AdminUser,
    HxRequest(is_htmx): HxRequest,
    session: Session,
    State(state): State<AppState>,
    Valid(form): Valid<LeagueInput>,
) -> Result<impl IntoResponse, AppError> {
    let league = state
        .db
        .write_tx(async |conn| -> Result<_, sqlx::Error> {
            leagues::create(&mut *conn, &form.name).await
        })
        .await?;

    // Carry the new league to /teams/new in the session; league resolution
    // rejects leagues where the user has no team.
    super::set_pending_creation(&session, league.id).await?;

    Ok(redirect(is_htmx, "/teams/new"))
}

#[derive(Template)]
#[template(path = "leagues/settings.html", blocks = ["form"])]
pub struct LeagueSettingsTemplate {
    errors: FormErrors,
    name: String,
    chrome: Chrome,
}
form_view!(LeagueSettingsTemplate);

impl LeagueSettingsTemplate {
    fn new(name: String, errors: FormErrors) -> Self {
        Self {
            errors,
            name,
            chrome: Chrome::unlit("League Settings"),
        }
    }
}

/// Validated like a new league, but rendered back into the settings page on
/// error.
#[derive(Deserialize, Validate)]
#[serde(transparent)]
#[garde(transparent)]
pub struct LeagueSettingsInput(#[garde(dive)] LeagueInput);

impl FormInput for LeagueSettingsInput {
    type View = LeagueSettingsTemplate;
    type Ctx = ();

    fn normalize(&mut self) {
        self.0.normalize();
    }

    fn to_view(&self, (): (), errors: FormErrors) -> Self::View {
        LeagueSettingsTemplate::new(self.0.name.clone(), errors)
    }
}

pub async fn settings(
    _: Commissioner,
    CurrentLeague(league): CurrentLeague,
) -> Result<Html<String>, AppError> {
    Ok(Html(
        LeagueSettingsTemplate::new(league.name, FormErrors::default()).render()?,
    ))
}

pub async fn update_settings(
    _: Commissioner,
    CurrentLeague(league): CurrentLeague,
    HxRequest(is_htmx): HxRequest,
    messages: Messages,
    State(state): State<AppState>,
    Valid(LeagueSettingsInput(form)): Valid<LeagueSettingsInput>,
) -> Result<Response, AppError> {
    state
        .db
        .write_tx(async |conn| leagues::update_name(&mut *conn, league.id, &form.name).await)
        .await?;

    messages.success("League name saved.");
    Ok(redirect(is_htmx, "/leagues/settings"))
}

#[derive(Deserialize)]
pub struct SwitchInput {
    league_id: i64,
}

/// POST /leagues/switch — set the session's active league. Allowed only for
/// users with a team in the league, admin included.
pub async fn switch(
    CurrentUser(user): CurrentUser,
    session: Session,
    HxRequest(is_htmx): HxRequest,
    State(state): State<AppState>,
    Form(input): Form<SwitchInput>,
) -> Result<Response, AppError> {
    if usable_league(&state, &user, input.league_id)
        .await?
        .is_none()
    {
        return Err(AppError::Forbidden);
    }
    set_active(&session, input.league_id).await?;
    Ok(redirect(is_htmx, "/"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn form_accepts_valid_and_accented() {
        for name in ["Sunday Funday", "4th & Long", "José's Heroes"] {
            let form = LeagueInput {
                name: name.to_string(),
            };
            assert!(form.validate().is_ok(), "{name} should be valid");
        }
    }

    #[test]
    fn form_rejects_empty_and_emoji_and_symbols() {
        for name in ["", "🏈Team🏈", "★Champs★"] {
            let form = LeagueInput {
                name: name.to_string(),
            };
            assert!(form.validate().is_err(), "{name:?} should be rejected");
        }
    }
}
