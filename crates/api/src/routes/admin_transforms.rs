//! Stream transforms in admin (server spec 5.24): available implementations, rules
//! and a test on a specific source. The API never returns keys and parameters.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use kinovna_db::roots;
use kinovna_db::transforms::{self as db_transforms, RuleRow};
use kinovna_media::analysis::summary::badges;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use time::OffsetDateTime;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::auth::{Allowed, perm};
use crate::error::{AppError, AppResult, Problem};
use crate::routes::admin_roots::load_root;
use crate::services::analysis;
use crate::services::sources::{ManualTransform, decrypt_config, encrypt_config, prepare_local};
use crate::state::AppState;

pub const TAG: &str = "admin-transforms";

#[derive(Debug, Serialize, ToSchema)]
pub struct TransformInfo {
    pub id: String,
    /// JSON schema of the configuration for the generated form.
    #[schema(value_type = HashMap<String, serde_json::Value>)]
    pub schema: Value,
}

/// Available transform implementations.
#[utoipa::path(get, path = "/admin/transforms", tag = TAG, security(("bearer" = [])), responses((status = 200, body = Vec<TransformInfo>)))]
pub async fn list_transforms(
    State(state): State<AppState>,
    _admin: Allowed<perm::StorageBrowse>,
) -> Json<Vec<TransformInfo>> {
    let mut list: Vec<TransformInfo> = state
        .extensions()
        .transforms()
        .map(|t| TransformInfo {
            id: t.id().to_owned(),
            schema: t.config_schema().0,
        })
        .collect();
    list.sort_by(|a, b| a.id.cmp(&b.id));
    Json(list)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum RuleScopeDto {
    Global,
    Root,
    HttpDomain,
}

impl RuleScopeDto {
    fn as_str(self) -> &'static str {
        match self {
            Self::Global => "global",
            Self::Root => "root",
            Self::HttpDomain => "http_domain",
        }
    }

    fn parse(s: &str) -> Self {
        match s {
            "root" => Self::Root,
            "http_domain" => Self::HttpDomain,
            _ => Self::Global,
        }
    }
}

#[derive(Debug, Serialize, ToSchema)]
pub struct RuleDto {
    pub id: Uuid,
    pub name: String,
    pub transform_id: String,
    pub scope: RuleScopeDto,
    /// `root_id` or domain.
    pub scope_value: Option<String>,
    pub auto_detect: bool,
    pub priority: i32,
    pub enabled: bool,
    #[serde(with = "time::serde::rfc3339")]
    #[schema(value_type = String, format = DateTime)]
    pub created_at: OffsetDateTime,
    #[serde(with = "time::serde::rfc3339")]
    #[schema(value_type = String, format = DateTime)]
    pub updated_at: OffsetDateTime,
}

impl From<RuleRow> for RuleDto {
    fn from(r: RuleRow) -> Self {
        Self {
            id: r.id,
            name: r.name,
            transform_id: r.transform_id,
            scope: RuleScopeDto::parse(&r.scope),
            scope_value: r.scope_value,
            auto_detect: r.auto_detect,
            priority: r.priority,
            enabled: r.enabled,
            created_at: r.created_at,
            updated_at: r.updated_at,
        }
    }
}

/// Transform rules (without configuration).
#[utoipa::path(get, path = "/admin/transforms/rules", tag = TAG, security(("bearer" = [])), responses((status = 200, body = Vec<RuleDto>)))]
pub async fn list_rules(
    State(state): State<AppState>,
    _admin: Allowed<perm::Storage>,
) -> AppResult<Json<Vec<RuleDto>>> {
    Ok(Json(
        db_transforms::list(state.db())
            .await?
            .into_iter()
            .map(RuleDto::from)
            .collect(),
    ))
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct RuleInput {
    pub name: Option<String>,
    pub transform_id: Option<String>,
    pub scope: Option<RuleScopeDto>,
    pub scope_value: Option<String>,
    pub auto_detect: Option<bool>,
    pub priority: Option<i32>,
    pub enabled: Option<bool>,
    /// Key and parameters according to the transform's schema. Omit on edit = unchanged.
    #[schema(value_type = Option<HashMap<String, serde_json::Value>>)]
    pub config: Option<Value>,
}

async fn apply_input(
    state: &AppState,
    rule: &mut RuleRow,
    input: RuleInput,
    creating: bool,
) -> AppResult<()> {
    if let Some(name) = input.name {
        let name = name.trim().to_owned();
        if !(1..=128).contains(&name.chars().count()) {
            return Err(AppError::field("name", "name must be 1–128 characters"));
        }
        rule.name = name;
    } else if creating {
        return Err(AppError::field("name", "name is required"));
    }
    if let Some(id) = input.transform_id {
        rule.transform_id = id;
    }
    if state.extensions().transform(&rule.transform_id).is_none() {
        return Err(AppError::field("transform_id", "unknown transform"));
    }
    let scope = input.scope.unwrap_or(RuleScopeDto::parse(&rule.scope));
    let scope_value = if input.scope.is_some() || input.scope_value.is_some() {
        input
            .scope_value
            .map(|v| v.trim().to_owned())
            .filter(|v| !v.is_empty())
    } else {
        rule.scope_value.clone()
    };
    rule.scope_value = match scope {
        RuleScopeDto::Global => None,
        RuleScopeDto::Root => {
            let id: Uuid = scope_value
                .as_deref()
                .and_then(|v| v.parse().ok())
                .ok_or_else(|| AppError::field("scope_value", "provide a storage root ID"))?;
            roots::get(state.db(), id)
                .await?
                .ok_or_else(|| AppError::field("scope_value", "root does not exist"))?;
            Some(id.to_string())
        }
        RuleScopeDto::HttpDomain => {
            let domain = scope_value
                .map(|d| d.trim_start_matches("*.").to_ascii_lowercase())
                .filter(|d| {
                    d.contains('.')
                        && d.chars()
                            .all(|c| c.is_ascii_alphanumeric() || ".-".contains(c))
                })
                .ok_or_else(|| {
                    AppError::field("scope_value", "provide a domain, e.g. cdn.example.com")
                })?;
            Some(domain)
        }
    };
    rule.scope = scope.as_str().to_owned();
    rule.auto_detect = input.auto_detect.unwrap_or(rule.auto_detect);
    rule.priority = input.priority.unwrap_or(rule.priority);
    rule.enabled = input.enabled.unwrap_or(rule.enabled);
    match input.config {
        Some(config) if config.is_object() => {
            rule.config = encrypt_config(state.secrets().current().keyring(), &config);
        }
        Some(_) => {
            return Err(AppError::field("config", "config must be a JSON object"));
        }
        None if creating => return Err(AppError::field("config", "config is required")),
        None => {}
    }
    Ok(())
}

/// New rule. It is not applied to existing sources automatically.
#[utoipa::path(
    post,
    path = "/admin/transforms/rules",
    tag = TAG,
    security(("bearer" = [])),
    request_body = RuleInput,
    responses((status = 201, body = RuleDto), (status = 422, body = Problem))
)]
pub async fn create_rule(
    State(state): State<AppState>,
    _admin: Allowed<perm::Storage>,
    Json(input): Json<RuleInput>,
) -> AppResult<(StatusCode, Json<RuleDto>)> {
    let now = OffsetDateTime::now_utc();
    let mut rule = RuleRow {
        id: Uuid::now_v7(),
        name: String::new(),
        transform_id: input.transform_id.clone().unwrap_or_default(),
        scope: "global".into(),
        scope_value: None,
        auto_detect: false,
        config: Vec::new(),
        priority: 0,
        enabled: true,
        created_at: now,
        updated_at: now,
    };
    apply_input(&state, &mut rule, input, true).await?;
    db_transforms::insert(state.db(), &rule).await?;
    Ok((StatusCode::CREATED, Json(rule.into())))
}

/// Rule edit.
#[utoipa::path(
    put,
    path = "/admin/transforms/rules/{id}",
    tag = TAG,
    security(("bearer" = [])),
    params(("id" = Uuid, Path)),
    request_body = RuleInput,
    responses((status = 200, body = RuleDto), (status = 404, body = Problem), (status = 422, body = Problem))
)]
pub async fn update_rule(
    State(state): State<AppState>,
    _admin: Allowed<perm::Storage>,
    Path(id): Path<Uuid>,
    Json(input): Json<RuleInput>,
) -> AppResult<Json<RuleDto>> {
    let mut rule = db_transforms::get(state.db(), id)
        .await?
        .ok_or(AppError::NotFound)?;
    apply_input(&state, &mut rule, input, false).await?;
    rule.updated_at = OffsetDateTime::now_utc();
    db_transforms::update(state.db(), &rule).await?;
    Ok(Json(rule.into()))
}

/// Rule deletion. Sources that use it keep their transform.
#[utoipa::path(
    delete,
    path = "/admin/transforms/rules/{id}",
    tag = TAG,
    security(("bearer" = [])),
    params(("id" = Uuid, Path)),
    responses((status = 204), (status = 404, body = Problem))
)]
pub async fn delete_rule(
    State(state): State<AppState>,
    _admin: Allowed<perm::Storage>,
    Path(id): Path<Uuid>,
) -> AppResult<StatusCode> {
    if !db_transforms::delete(state.db(), id).await? {
        return Err(AppError::NotFound);
    }
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct TransformTest {
    pub root_id: Uuid,
    pub rel_path: String,
    /// Manual transform choice. Without it the rule or automatic detection is used.
    pub transform_id: Option<String>,
    /// Configuration of the manual transform, or `rule_id` for configuration from a rule.
    #[schema(value_type = Option<HashMap<String, serde_json::Value>>)]
    pub config: Option<Value>,
    pub rule_id: Option<Uuid>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct StreamBrief {
    pub index: i32,
    pub kind: String,
    pub codec: String,
    pub language: Option<String>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct TransformTestResult {
    /// ffprobe recognized the file after the transform as a valid container.
    pub ok: bool,
    /// Transform used (`null` = no transform).
    pub transform_id: Option<String>,
    /// Rule the transform comes from.
    pub rule_id: Option<Uuid>,
    pub size: Option<u64>,
    pub plain_size: Option<u64>,
    pub container: Option<String>,
    pub duration_ms: Option<i64>,
    pub streams: Vec<StreamBrief>,
    pub badges: Vec<String>,
    pub warnings: Vec<String>,
    pub error: Option<String>,
}

/// Transform test on a source: decodes the header, runs ffprobe and MediaInfo and shows the result.
#[utoipa::path(
    post,
    path = "/admin/transforms/test",
    tag = TAG,
    security(("bearer" = [])),
    request_body = TransformTest,
    responses((status = 200, body = TransformTestResult), (status = 404, body = Problem), (status = 422, body = Problem))
)]
pub async fn test_transform(
    State(state): State<AppState>,
    _admin: Allowed<perm::Storage>,
    Json(req): Json<TransformTest>,
) -> AppResult<Json<TransformTestResult>> {
    let root = load_root(&state, req.root_id).await?;
    let manual = match (req.transform_id, req.config, req.rule_id) {
        (Some(transform_id), Some(config), _) => Some(ManualTransform {
            transform_id,
            config,
        }),
        (transform_id, None, Some(rule_id)) => {
            let rule = db_transforms::get(state.db(), rule_id)
                .await?
                .ok_or(AppError::NotFound)?;
            let config = decrypt_config(state.secrets().current().keyring(), &rule.config)?;
            Some(ManualTransform {
                transform_id: transform_id.unwrap_or(rule.transform_id),
                config,
            })
        }
        (Some(_), None, None) => {
            return Err(AppError::field("config", "provide a config or rule_id"));
        }
        (None, Some(_), _) => {
            return Err(AppError::field(
                "transform_id",
                "specify a transform for a manual config",
            ));
        }
        (None, None, None) => None,
    };
    let prepared = prepare_local(&state, &root, &req.rel_path, manual).await?;
    let plain_size = prepared.source.plain_size().await;
    let mut result = TransformTestResult {
        ok: false,
        transform_id: prepared.transform_id.clone(),
        rule_id: prepared.rule_id,
        size: prepared.info.size,
        plain_size: plain_size.as_ref().ok().copied(),
        container: None,
        duration_ms: None,
        streams: Vec::new(),
        badges: Vec::new(),
        warnings: Vec::new(),
        error: None,
    };
    if let Err(err) = plain_size {
        result.error = Some(err.to_string());
        return Ok(Json(result));
    }
    match analysis::run(&state, prepared.source, prepared.info.file_name.as_deref()).await {
        Ok(probe) => {
            result.ok = true;
            result.container = probe.analysis.container.clone();
            result.duration_ms = probe.analysis.duration_ms;
            result.badges = badges(&probe.summary);
            result.warnings = probe.analysis.warnings.clone();
            result.streams = probe
                .analysis
                .streams
                .iter()
                .map(|s| StreamBrief {
                    index: s.stream_index,
                    kind: s.kind().as_str().to_owned(),
                    codec: s.codec.clone(),
                    language: s.language.clone(),
                })
                .collect();
        }
        Err(err) => result.error = Some(err.to_string()),
    }
    Ok(Json(result))
}
