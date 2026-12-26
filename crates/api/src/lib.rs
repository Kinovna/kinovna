//! HTTP API: handlers, DTOs, OpenAPI and core services (settings, secrets, events).

pub mod auth;
pub mod compression;
pub mod dto;
pub mod error;
pub mod http_range;
mod routes;
pub mod services;
mod state;

use std::time::Duration;

use axum::Router;
use axum::extract::DefaultBodyLimit;
use axum::http::{HeaderName, Method, Request, StatusCode, header};
use axum::response::Response;
use axum::routing::get;
use tower_http::cors::{Any, CorsLayer};
use tower_http::request_id::{MakeRequestUuid, PropagateRequestIdLayer, SetRequestIdLayer};
use tower_http::trace::TraceLayer;
use utoipa::openapi::security::{HttpAuthScheme, HttpBuilder, SecurityScheme};
use utoipa::{Modify, OpenApi};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use utoipa_scalar::{Scalar, Servable};

pub use state::{AppState, CoreConfig, StateParts, ToolPaths};

/// Prefix of the public API.
pub const API_PREFIX: &str = "/api/v1";

const REQUEST_ID: HeaderName = HeaderName::from_static("x-request-id");

struct BearerAuth;

impl Modify for BearerAuth {
    fn modify(&self, openapi: &mut utoipa::openapi::OpenApi) {
        let components = openapi.components.get_or_insert_with(Default::default);
        components.add_security_scheme(
            "bearer",
            SecurityScheme::Http(
                HttpBuilder::new()
                    .scheme(HttpAuthScheme::Bearer)
                    .bearer_format("JWT")
                    .build(),
            ),
        );
    }
}

#[derive(OpenApi)]
#[openapi(
    info(title = "Kinovna API", description = "Home media server focused on direct play."),
    modifiers(&BearerAuth),
    tags(
        (name = routes::health::TAG, description = "Server health"),
        (name = routes::setup::TAG, description = "First-run setup wizard"),
        (name = routes::auth::TAG, description = "Sign-in, tokens and TV pairing"),
        (name = routes::registration::TAG, description = "Registration: invitation links and open sign-up"),
        (name = routes::me::TAG, description = "Signed-in user and their devices"),
        (name = routes::clients::TAG, description = "Client app releases"),
        (name = routes::notifications::TAG, description = "Notifications of the signed-in user"),
        (name = routes::profiles::TAG, description = "Profiles of an account and parental lock"),
        (name = routes::admin_users::TAG, description = "User and device management"),
        (name = routes::admin_roles::TAG, description = "Roles and permissions"),
        (name = routes::admin_settings::TAG, description = "Server settings"),
        (name = routes::admin_system::TAG, description = "System"),
        (name = routes::admin_roots::TAG, description = "Storage: roots and file browsing"),
        (name = routes::admin_transforms::TAG, description = "Stream transforms"),
        (name = routes::items::TAG, description = "Library: listing, details, images"),
        (name = routes::admin_items::TAG, description = "Library management: adding titles and sources"),
        (name = routes::admin_pending::TAG, description = "Optional storage scan and the queue of found files"),
        (name = routes::admin_tasks::TAG, description = "Scheduled tasks"),
        (name = routes::admin_plugins::TAG, description = "Plugins: installed, catalogs, install and updates"),
        (name = routes::admin_jobs::TAG, description = "Background job queue"),
        (name = routes::watch::TAG, description = "Watch state, home screen and item actions from extensions"),
        (name = routes::playback::TAG, description = "Device capabilities, playback plan and streaming"),
        (name = routes::lists::TAG, description = "Favorites, watchlist and custom lists"),
        (name = routes::events::TAG, description = "Live server events (SSE)"),
        (name = routes::subtitles::TAG, description = "Subtitles for clients, subtitle extensions and compatible audio"),
        (name = routes::uploads::TAG, description = "Chunked file uploads into storage roots (opened by plugins)"),
    ),
)]
struct ApiDoc;

fn v1_router() -> OpenApiRouter<AppState> {
    use routes::{
        admin_items, admin_jobs, admin_pending, admin_plugins, admin_roles, admin_roots,
        admin_settings, admin_sources, admin_system, admin_tasks, admin_transforms, admin_users,
        auth, events, hls, items, lists, me, notifications, people, playback, plugin_pages,
        profiles, registration, setup, subtitles, uploads as file_uploads, watch,
    };
    // uploading images and subtitles needs a larger body than the default 2 MB
    let uploads = OpenApiRouter::new()
        .routes(routes!(admin_items::upload_image))
        .routes(routes!(subtitles::upload_subtitle))
        .routes(routes!(profiles::set_avatar, profiles::delete_avatar))
        .layer(DefaultBodyLimit::max(26 * 1024 * 1024));
    // plugin packages are executable files
    let packages = OpenApiRouter::new()
        .routes(routes!(admin_plugins::inspect_package))
        .routes(routes!(admin_plugins::upload_plugin))
        .layer(DefaultBodyLimit::max(
            kinovna_plugins::package::MAX_PACKAGE_BYTES,
        ));
    // media via signed URLs (stream, HLS, subtitles): players on a different origin (Chromecast
    // receiver) read them via CORS; access is protected by the signature in the URL, not by origin or cookies
    let media = OpenApiRouter::new()
        .routes(routes!(playback::stream))
        .routes(routes!(playback::download))
        .routes(routes!(hls::file))
        .routes(routes!(subtitles::subtitle))
        .layer(
            CorsLayer::new()
                .allow_origin(Any)
                .allow_methods([Method::GET, Method::HEAD])
                .allow_headers([header::RANGE])
                .expose_headers([
                    header::CONTENT_LENGTH,
                    header::CONTENT_RANGE,
                    header::ACCEPT_RANGES,
                ]),
        );
    // rest of the API: CORS for clients from a different origin (TV apps from `file://`), media and UI
    // of plugins have their own rules and do not belong in the layer (the browser rejects duplicated headers)
    let api = OpenApiRouter::new()
        .routes(routes!(setup::status, setup::setup))
        .routes(routes!(setup::test))
        .routes(routes!(auth::login))
        .routes(routes!(auth::refresh))
        .routes(routes!(auth::logout))
        .routes(routes!(auth::pair_start))
        .routes(routes!(auth::pair_approve))
        .routes(routes!(auth::pair_poll))
        .routes(routes!(registration::registration_info))
        .routes(routes!(registration::register))
        .routes(routes!(
            registration::list_invites,
            registration::create_invite
        ))
        .routes(routes!(registration::delete_invite))
        .routes(routes!(me::me))
        .routes(routes!(me::set_language))
        .routes(routes!(me::my_integrations))
        .routes(routes!(me::update_integration, me::disconnect_integration))
        .routes(routes!(me::test_integration))
        .routes(routes!(me::account_status, me::account_start))
        .routes(routes!(me::account_poll))
        .routes(routes!(me::change_password))
        .routes(routes!(me::my_devices))
        .routes(routes!(routes::clients::latest))
        .routes(routes!(me::delete_my_device))
        .routes(routes!(me::sign_out_other_devices))
        .routes(routes!(me::track_preferences, me::set_track_preferences))
        .routes(routes!(me::subtitle_style, me::set_subtitle_style))
        .routes(routes!(notifications::list, notifications::delete_all))
        .routes(routes!(notifications::read_all))
        .routes(routes!(notifications::read))
        .routes(routes!(notifications::delete))
        .routes(routes!(profiles::list, profiles::create))
        .routes(routes!(profiles::update, profiles::delete))
        .routes(routes!(profiles::switch))
        .routes(routes!(profiles::set_pin))
        .routes(routes!(profiles::unlock))
        .routes(routes!(profiles::avatar))
        .routes(routes!(admin_users::list_users, admin_users::create_user))
        .routes(routes!(admin_roles::permissions))
        .routes(routes!(admin_roles::list_roles, admin_roles::create_role))
        .routes(routes!(admin_roles::update_role, admin_roles::delete_role))
        .routes(routes!(admin_users::update_user, admin_users::delete_user))
        .routes(routes!(admin_users::impersonate))
        .routes(routes!(admin_users::list_devices))
        .routes(routes!(admin_users::delete_device))
        .routes(routes!(admin_users::sign_out_devices))
        .routes(routes!(
            admin_settings::get_settings,
            admin_settings::update_settings
        ))
        .routes(routes!(admin_settings::test_settings))
        .routes(routes!(admin_settings::rotate_secret))
        .routes(routes!(admin_settings::audit))
        .routes(routes!(admin_system::logs))
        .routes(routes!(admin_system::info))
        .routes(routes!(admin_system::overview))
        .routes(routes!(admin_system::attention))
        .routes(routes!(admin_roots::list_roots, admin_roots::create_root))
        .routes(routes!(admin_roots::update_root, admin_roots::delete_root))
        .routes(routes!(admin_roots::browse_root))
        .routes(routes!(admin_roots::browse_system))
        .routes(routes!(
            admin_pending::start_scan,
            admin_pending::scan_status
        ))
        .routes(routes!(admin_pending::list_pending))
        .routes(routes!(admin_pending::dismiss))
        .routes(routes!(admin_pending::restore))
        .routes(routes!(admin_transforms::list_transforms))
        .routes(routes!(
            admin_transforms::list_rules,
            admin_transforms::create_rule
        ))
        .routes(routes!(
            admin_transforms::update_rule,
            admin_transforms::delete_rule
        ))
        .routes(routes!(admin_transforms::test_transform))
        .routes(routes!(items::list))
        .routes(routes!(items::genres))
        .routes(routes!(people::person))
        .routes(routes!(people::person_image))
        .routes(routes!(items::detail))
        .routes(routes!(items::children))
        .routes(routes!(items::image))
        .routes(routes!(admin_items::tmdb_search))
        .routes(routes!(admin_items::parse_name))
        .routes(routes!(admin_items::create))
        .routes(routes!(admin_items::update, admin_items::delete))
        .routes(routes!(admin_items::rematch))
        .routes(routes!(admin_items::lock))
        .routes(routes!(admin_items::unlock))
        .routes(routes!(admin_sources::link_sources))
        .routes(routes!(admin_sources::analyze))
        .routes(routes!(admin_sources::commit))
        .routes(routes!(
            admin_sources::update_file,
            admin_sources::delete_file
        ))
        .routes(routes!(admin_sources::reanalyze))
        .routes(routes!(admin_sources::relink))
        .routes(routes!(admin_sources::locate))
        .routes(routes!(admin_sources::external_candidates))
        .routes(routes!(admin_sources::add_external_tracks))
        .routes(routes!(
            admin_sources::set_transform,
            admin_sources::delete_transform
        ))
        .routes(routes!(admin_sources::patch_stream))
        .routes(routes!(
            playback::get_capabilities,
            playback::put_capabilities,
            playback::reset_capabilities
        ))
        .routes(routes!(playback::plan))
        .routes(routes!(playback::download_link))
        .routes(routes!(hls::seek))
        .routes(routes!(hls::end))
        .routes(routes!(admin_items::refresh_item))
        .routes(routes!(admin_items::refresh_all_metadata))
        .routes(routes!(admin_items::metadata_sources))
        .routes(routes!(admin_items::metadata_copies))
        .routes(routes!(admin_items::convert_copies))
        .routes(routes!(admin_jobs::list_jobs))
        .routes(routes!(admin_jobs::retry_job))
        .routes(routes!(admin_jobs::cancel_job))
        .routes(routes!(admin_plugins::list_plugins))
        .routes(routes!(admin_plugins::plugin_catalog))
        .routes(routes!(admin_plugins::install_plugin))
        .routes(routes!(admin_plugins::update_plugin))
        .routes(routes!(admin_plugins::set_auto_update))
        .routes(routes!(admin_plugins::enable_plugin))
        .routes(routes!(admin_plugins::disable_plugin))
        .routes(routes!(admin_plugins::restart_plugin))
        .routes(routes!(admin_plugins::uninstall_plugin))
        .routes(routes!(plugin_pages::list_pages))
        .routes(routes!(plugin_pages::call_page))
        .routes(routes!(
            file_uploads::upload_status,
            file_uploads::upload_chunk,
            file_uploads::cancel_upload
        ))
        .routes(routes!(admin_tasks::list_tasks))
        .routes(routes!(admin_tasks::get_task))
        .routes(routes!(admin_tasks::run_task))
        .routes(routes!(admin_tasks::set_schedule))
        .routes(routes!(admin_tasks::task_history))
        .routes(routes!(watch::progress))
        .routes(routes!(watch::mark_watched, watch::unmark_watched))
        .routes(routes!(watch::set_preferred_version))
        .routes(routes!(watch::home))
        .routes(routes!(watch::home_layout, watch::set_home_layout))
        .routes(routes!(watch::item_actions))
        .routes(routes!(watch::invoke_action))
        .routes(routes!(watch::track_actions))
        .routes(routes!(watch::invoke_track_action))
        .routes(routes!(events::events))
        .routes(routes!(lists::my_lists, lists::create_list))
        .routes(routes!(
            lists::list_detail,
            lists::update_list,
            lists::delete_list
        ))
        .routes(routes!(lists::add_list_item, lists::remove_list_item))
        .routes(routes!(lists::reorder_list))
        .routes(routes!(lists::list_shares, lists::update_list_shares))
        .routes(routes!(lists::share_users))
        .routes(routes!(lists::add_favorite, lists::remove_favorite))
        .routes(routes!(lists::add_watchlist, lists::remove_watchlist))
        .routes(routes!(subtitles::subtitle_providers))
        .routes(routes!(subtitles::search_subtitles))
        .routes(routes!(subtitles::download_subtitle))
        .routes(routes!(subtitles::delete_external_track))
        .routes(routes!(subtitles::generate_audio))
        .merge(uploads)
        .merge(packages)
        .layer(api_cors());
    OpenApiRouter::new().merge(media).merge(api)
}

/// CORS for the API: TV apps (Tizen, webOS) run from local files and every call is
/// cross-origin. The API authenticates only by the `Authorization: Bearer` header, no cookies, so
/// any origin opens nothing: a foreign page has no token. `allow_credentials` must not be
/// enabled. The browser caches the preflight for an hour.
fn api_cors() -> CorsLayer {
    CorsLayer::new()
        .allow_origin(Any)
        .allow_methods([
            Method::GET,
            Method::HEAD,
            Method::POST,
            Method::PUT,
            Method::PATCH,
            Method::DELETE,
        ])
        .allow_headers([
            header::AUTHORIZATION,
            header::CONTENT_TYPE,
            header::ACCEPT,
            header::RANGE,
        ])
        .expose_headers([
            header::CONTENT_LENGTH,
            header::CONTENT_RANGE,
            header::CONTENT_DISPOSITION,
            header::RETRY_AFTER,
            REQUEST_ID,
        ])
        .max_age(Duration::from_secs(3600))
}

/// Router of the internal source endpoint (separate listener on loopback, outside OpenAPI).
pub fn internal_router(state: AppState) -> Router {
    routes::internal::router(state)
}

fn api_router() -> OpenApiRouter<AppState> {
    let health = OpenApiRouter::new()
        .routes(routes!(routes::health::health))
        .routes(routes!(routes::health::ready))
        .layer(api_cors());
    OpenApiRouter::with_openapi(ApiDoc::openapi())
        .merge(health)
        .nest(API_PREFIX, v1_router())
}

/// OpenAPI specification. The single source of truth for clients (`openapi/openapi.json`).
pub fn openapi() -> utoipa::openapi::OpenApi {
    let mut api = api_router().split_for_parts().1;
    api.info.version = env!("CARGO_PKG_VERSION").to_owned();
    api.info.license = None;
    api
}

/// Complete server router including middleware.
pub fn router(state: AppState) -> Router {
    let (routes, _) = api_router().split_for_parts();
    let spec = openapi();
    let spec_json = serde_json::to_string(&spec).expect("OpenAPI spec serializes");

    routes
        .route(
            &format!("{API_PREFIX}/openapi.json"),
            get(move || async move { ([(header::CONTENT_TYPE, "application/json")], spec_json) }),
        )
        .route(
            &format!("{API_PREFIX}/plugin-ui/{{plugin}}/{{token}}/{{*file}}"),
            get(routes::plugin_pages::ui_file),
        )
        .merge(Scalar::with_url(format!("{API_PREFIX}/docs"), spec))
        .fallback(|| async {
            error::problem_response(StatusCode::NOT_FOUND, "not_found", None, vec![])
        })
        .with_state(state)
        .layer(
            TraceLayer::new_for_http()
                .make_span_with(|req: &Request<_>| {
                    let request_id = req
                        .headers()
                        .get(&REQUEST_ID)
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or_default();
                    // Path only: the query may contain URL signatures.
                    // `user` is filled in by sign-in (AuthUser) once known
                    tracing::info_span!(
                        "http",
                        method = %req.method(),
                        path = %req.uri().path(),
                        request_id,
                        user = tracing::field::Empty,
                        waited_ms = tracing::field::Empty
                    )
                })
                .on_response(|res: &Response, latency: Duration, _span: &tracing::Span| {
                    tracing::info!(
                        status = res.status().as_u16(),
                        latency_ms = latency.as_millis() as u64,
                        "response"
                    );
                }),
        )
        .layer(PropagateRequestIdLayer::new(REQUEST_ID))
        .layer(SetRequestIdLayer::new(REQUEST_ID, MakeRequestUuid))
}
