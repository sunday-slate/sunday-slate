use crate::assets::StaticAssetService;
use crate::mail::Mailer;
use crate::{
    AppState, Db, admin, auth, contests, draft_entry, entries, fantasy_teams, health, home,
    invites, leagues, mail, players, rules, sessions, standings,
};
use axum::Router;
use axum_login::{AuthManagerLayerBuilder, login_required};
use tower_http::services::ServeDir;

pub fn build(state: AppState, session_layer: sessions::Layer) -> Router {
    let auth_layer = AuthManagerLayerBuilder::new(state.db.clone(), session_layer).build();

    let mut protected = Router::new()
        .merge(home::router())
        .merge(standings::router())
        .merge(rules::router())
        .merge(contests::router())
        .merge(entries::router())
        .merge(draft_entry::router())
        .merge(players::router())
        .merge(leagues::router())
        .merge(fantasy_teams::router())
        .merge(invites::commissioner_router())
        .merge(admin::router(state.clone()))
        .merge(admin::nfl_data_router(state.clone()));

    // Without SMTP, admins read outgoing mail here to relay links by hand.
    if matches!(state.mailer, Mailer::Capture(_, _)) {
        protected = protected.merge(mail::capture::router(state.clone()));
    }

    let session_routes = protected
        .route_layer(login_required!(Db, login_url = "/login"))
        .merge(auth::router())
        .merge(invites::public_router());

    // auth_layer must stay last in this list
    let session_routes = session_routes
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            crate::context::request_ctx,
        ))
        .layer(axum::middleware::from_fn(crate::flash::htmx_flash))
        .layer(axum_messages::MessagesManagerLayer)
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            auth::bootstrap,
        ))
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            leagues::resolve,
        ))
        .layer(auth_layer);

    let media_dir = state.config.media_dir.clone();

    // Static assets and the health probe, outside the session layer
    let app = Router::new()
        .nest_service("/static", StaticAssetService)
        .nest_service("/media", ServeDir::new(media_dir))
        .merge(health::router())
        .merge(session_routes)
        .with_state(state);

    // Outermost: fallbacks, assets, health, and auth failures included.
    crate::compression::compress(app).layer(axum::middleware::from_fn(
        crate::observability::request_logging,
    ))
}
