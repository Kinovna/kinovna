//! Unified API error serialized as RFC 9457 `application/problem+json`.

use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::Serialize;
use utoipa::ToSchema;

use crate::services::settings::SettingsError;

pub const PROBLEM_JSON: &str = "application/problem+json";

/// Error of a specific input field.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct FieldError {
    pub field: String,
    pub message: String,
}

/// Error response body (RFC 9457).
#[derive(Debug, Serialize, ToSchema)]
pub struct Problem {
    /// URI identifying the kind of error (`about:blank` if not specified).
    #[serde(rename = "type")]
    pub kind: String,
    pub title: String,
    pub status: u16,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// Machine-readable error code, e.g. `not_found`, `invalid_credentials`.
    pub code: String,
    /// Errors of individual fields (for `validation_failed`).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub errors: Vec<FieldError>,
}

#[derive(Debug, thiserror::Error)]
pub enum AppError {
    #[error("not found")]
    NotFound,
    #[error("bad request: {0}")]
    BadRequest(String),
    /// Missing, invalid or expired sign-in. `code` is the machine-readable reason.
    #[error("unauthorized: {code}")]
    Unauthorized { code: &'static str, detail: String },
    #[error("forbidden")]
    Forbidden,
    /// The title is locked in the profile by parental control: it plays after entering the account PIN.
    #[error("pin required")]
    PinRequired,
    /// Access (subscription) expired: playback only after renewal.
    #[error("access expired")]
    AccessExpired,
    #[error("conflict: {0}")]
    Conflict(String),
    #[error("gone: {0}")]
    Gone(String),
    #[error("validation failed: {}", fields_text(.0))]
    Validation(Vec<FieldError>),
    #[error("service unavailable: {0}")]
    Unavailable(String),
    /// The account already plays the most videos allowed at once (the text is for the viewer).
    #[error("stream limit: {0}")]
    StreamLimit(String),
    /// Temporarily full (e.g. max HLS sessions): `503` with `Retry-After`.
    #[error("busy: {detail}")]
    Busy {
        detail: String,
        retry_after_secs: u64,
    },
    /// Too many attempts from one address (registration): `429` with `Retry-After`.
    #[error("too many requests")]
    TooManyRequests { retry_after_secs: u64 },
    /// Internal error: the detail is logged, not sent to the client.
    #[error(transparent)]
    Internal(Box<dyn std::error::Error + Send + Sync>),
}

/// `field: message; …` (for the log and job error).
fn fields_text(errors: &[FieldError]) -> String {
    errors
        .iter()
        .map(|e| format!("{}: {}", e.field, e.message))
        .collect::<Vec<_>>()
        .join("; ")
}

impl AppError {
    /// An error that retrying will not fix (invalid data, the title does not exist at the source).
    pub fn is_permanent(&self) -> bool {
        matches!(
            self,
            Self::Validation(_) | Self::BadRequest(_) | Self::NotFound | Self::Gone(_)
        )
    }

    /// Error for extensions (host API): the kind is preserved, the internal detail is logged.
    pub fn into_ext(self) -> kinovna_extensions::ExtError {
        use kinovna_extensions::ExtError;
        match self {
            Self::NotFound => ExtError::NotFound,
            Self::Validation(errors) => ExtError::Invalid(
                errors
                    .into_iter()
                    .map(|e| format!("{}: {}", e.field, e.message))
                    .collect::<Vec<_>>()
                    .join(", "),
            ),
            Self::BadRequest(m) | Self::Conflict(m) | Self::Gone(m) | Self::StreamLimit(m) => {
                ExtError::Invalid(m)
            }
            Self::Unavailable(m) => ExtError::Unavailable(m),
            Self::Busy { detail, .. } => ExtError::Unavailable(detail),
            Self::TooManyRequests { .. } => ExtError::Unavailable("too many requests".into()),
            Self::Forbidden
            | Self::PinRequired
            | Self::AccessExpired
            | Self::Unauthorized { .. } => ExtError::Unauthorized("not allowed".into()),
            Self::Internal(err) => {
                tracing::error!(error = %err, "host API failed");
                ExtError::Other("internal error".into())
            }
        }
    }

    pub fn internal(err: impl std::error::Error + Send + Sync + 'static) -> Self {
        Self::Internal(Box::new(err))
    }

    pub fn unauthorized(code: &'static str, detail: impl Into<String>) -> Self {
        Self::Unauthorized {
            code,
            detail: detail.into(),
        }
    }

    pub fn field(field: impl Into<String>, message: impl Into<String>) -> Self {
        Self::Validation(vec![FieldError {
            field: field.into(),
            message: message.into(),
        }])
    }

    fn parts(self) -> (StatusCode, &'static str, Option<String>, Vec<FieldError>) {
        match self {
            Self::NotFound => (StatusCode::NOT_FOUND, "not_found", None, vec![]),
            Self::BadRequest(d) => (StatusCode::BAD_REQUEST, "bad_request", Some(d), vec![]),
            Self::Unauthorized { code, detail } => {
                (StatusCode::UNAUTHORIZED, code, Some(detail), vec![])
            }
            Self::Forbidden => (StatusCode::FORBIDDEN, "forbidden", None, vec![]),
            Self::PinRequired => (
                StatusCode::FORBIDDEN,
                "pin_required",
                Some("the title is locked in this profile; unlock it with the account PIN".into()),
                vec![],
            ),
            Self::AccessExpired => (
                StatusCode::PAYMENT_REQUIRED,
                "access_expired",
                Some("access has expired; renew it to play".into()),
                vec![],
            ),
            Self::Conflict(d) => (StatusCode::CONFLICT, "conflict", Some(d), vec![]),
            Self::StreamLimit(d) => (StatusCode::CONFLICT, "stream_limit", Some(d), vec![]),
            Self::Gone(d) => (StatusCode::GONE, "gone", Some(d), vec![]),
            Self::Validation(errors) => (
                StatusCode::UNPROCESSABLE_ENTITY,
                "validation_failed",
                None,
                errors,
            ),
            Self::Unavailable(d) => (
                StatusCode::SERVICE_UNAVAILABLE,
                "unavailable",
                Some(d),
                vec![],
            ),
            Self::Busy { detail, .. } => (
                StatusCode::SERVICE_UNAVAILABLE,
                "busy",
                Some(detail),
                vec![],
            ),
            Self::TooManyRequests { .. } => (
                StatusCode::TOO_MANY_REQUESTS,
                "too_many_requests",
                Some("too many attempts; try again later".into()),
                vec![],
            ),
            Self::Internal(_) => (StatusCode::INTERNAL_SERVER_ERROR, "internal", None, vec![]),
        }
    }
}

impl From<sqlx::Error> for AppError {
    fn from(err: sqlx::Error) -> Self {
        Self::internal(err)
    }
}

impl From<kinovna_db::DbError> for AppError {
    fn from(err: kinovna_db::DbError) -> Self {
        Self::internal(err)
    }
}

impl From<SettingsError> for AppError {
    fn from(err: SettingsError) -> Self {
        match err {
            SettingsError::Invalid(errors) => Self::Validation(
                errors
                    .into_iter()
                    .map(|e| FieldError {
                        field: e.key,
                        message: e.message,
                    })
                    .collect(),
            ),
            SettingsError::Db(e) => Self::internal(e),
        }
    }
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        if let Self::Internal(err) = &self {
            tracing::error!(error = %err, "internal error");
        }
        let retry_after = match &self {
            Self::Busy {
                retry_after_secs, ..
            }
            | Self::TooManyRequests { retry_after_secs } => Some(*retry_after_secs),
            _ => None,
        };
        let (status, code, detail, errors) = self.parts();
        let mut response = problem_response(status, code, detail, errors);
        if let Some(secs) = retry_after {
            response
                .headers_mut()
                .insert(header::RETRY_AFTER, HeaderValue::from(secs));
        }
        response
    }
}

pub fn problem_response(
    status: StatusCode,
    code: &str,
    detail: Option<String>,
    errors: Vec<FieldError>,
) -> Response {
    let body = Problem {
        kind: "about:blank".to_owned(),
        title: status.canonical_reason().unwrap_or("Error").to_owned(),
        status: status.as_u16(),
        detail,
        code: code.to_owned(),
        errors,
    };
    let mut response = (status, axum::Json(body)).into_response();
    response
        .headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static(PROBLEM_JSON));
    response
}

pub type AppResult<T> = Result<T, AppError>;
