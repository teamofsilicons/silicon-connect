use axum::{
    Json,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use silicon_connect_core::{ApiError, ErrorEnvelope};

#[derive(Debug)]
pub struct Error(pub StatusCode, pub ApiError);
pub type Result<T> = std::result::Result<T, Error>;
impl Error {
    pub fn new(status: u16, code: &str, message: impl Into<String>, recovery: &str) -> Self {
        Self(
            StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR),
            ApiError {
                code: code.into(),
                message: message.into(),
                recovery: Some(recovery.into()),
                outcome_unknown: false,
            },
        )
    }
    pub fn bad(message: impl Into<String>) -> Self {
        Self::new(
            400,
            "invalid_input",
            message,
            "Inspect this command's help and correct the input.",
        )
    }
    pub fn denied() -> Self {
        Self::new(
            403,
            "access_denied",
            "You do not have access to this action.",
            "Ask the connection owner to grant access.",
        )
    }
    pub fn missing() -> Self {
        Self::new(
            404,
            "not_found",
            "This resource does not exist or is not available to you.",
            "List the resources your account can use, or ask their owner to share them with you.",
        )
    }
    pub fn expired() -> Self {
        Self::new(
            401,
            "authentication_required",
            "This request needs a Silicon Accounts access token for Silicon Connect (Authorization: Bearer <token>).",
            crate::accounts::SIGN_IN_AGAIN,
        )
    }
    pub fn internal() -> Self {
        Self::new(
            500,
            "internal_error",
            "The service could not complete this operation.",
            "Retry a read; inspect activity before repeating a write. Report the operation ID if this persists.",
        )
    }
}
/// The error in a response, for `with_hint`.
#[derive(Clone)]
struct Said(ApiError);
/// The same answer in the words of `/v1`: what to do next is the `hint`, not `recovery`.
pub fn with_hint(response: Response) -> Response {
    let Some(Said(error)) = response.extensions().get::<Said>().cloned() else {
        return response;
    };
    let (mut parts, _) = response.into_parts();
    parts.headers.remove(axum::http::header::CONTENT_LENGTH);
    let body = serde_json::json!({"error":{
        "code":error.code,"message":error.message,"hint":error.recovery,"outcome_unknown":error.outcome_unknown,
    }});
    Response::from_parts(parts, body.to_string().into())
}
impl IntoResponse for Error {
    fn into_response(self) -> Response {
        let said = Said(self.1.clone());
        let mut response = (self.0, Json(ErrorEnvelope { error: self.1 })).into_response();
        response.extensions_mut().insert(said);
        response
    }
}
impl From<rusqlite::Error> for Error {
    fn from(e: rusqlite::Error) -> Self {
        if matches!(e,rusqlite::Error::SqliteFailure(ref x,_) if x.code==rusqlite::ErrorCode::ConstraintViolation)
        {
            Self::new(
                409,
                "conflict",
                "A record with this identity or name already exists.",
                "Choose another name or update the existing resource.",
            )
        } else if matches!(e, rusqlite::Error::InvalidParameterName(ref why) if why == crate::database::ZERO_BYTE)
        {
            Self::bad(crate::database::ZERO_BYTE)
        } else {
            tracing::error!(error=%e,"storage failure");
            Self::internal()
        }
    }
}
impl From<serde_json::Error> for Error {
    fn from(_: serde_json::Error) -> Self {
        Self::internal()
    }
}
impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        tracing::error!(error=%e,"local storage failure");
        Self::internal()
    }
}
impl From<silicon_accounts_client::Error> for Error {
    fn from(e: silicon_accounts_client::Error) -> Self {
        tracing::warn!(code = %e.code(), "Silicon Accounts request failed");
        crate::accounts::unavailable(
            "Silicon Connect could not complete a Silicon Accounts request.",
        )
    }
}
impl From<silicon_connect_mcp::McpError> for Error {
    fn from(e: silicon_connect_mcp::McpError) -> Self {
        Self(StatusCode::BAD_GATEWAY,ApiError{code:e.code,message:e.message,recovery:Some("Inspect connection health, provider authentication and the tool schema before retrying.".into()),outcome_unknown:e.outcome_unknown})
    }
}
