use actix_web::{http::StatusCode, HttpResponse, ResponseError};
use serde_json::{json, Value};
use std::fmt;

#[derive(Debug)]
pub enum AppError {
	Status {
		status: StatusCode,
		body: Value,
	},
	DependencyUnavailable {
		request_id: Option<String>,
	},
	Internal {
		message: String,
		request_id: Option<String>,
	},
}

impl AppError {
	pub fn bad_request(message: impl Into<String>) -> Self {
		Self::status_msg(StatusCode::BAD_REQUEST, message)
	}

	pub fn unauthorized(message: impl Into<String>) -> Self {
		Self::status_msg(StatusCode::UNAUTHORIZED, message)
	}

	pub fn forbidden(message: impl Into<String>) -> Self {
		Self::status_msg(StatusCode::FORBIDDEN, message)
	}

	pub fn not_found(message: impl Into<String>) -> Self {
		Self::status_msg(StatusCode::NOT_FOUND, message)
	}

	pub fn conflict(message: impl Into<String>) -> Self {
		Self::status_msg(StatusCode::CONFLICT, message)
	}

	pub fn status_msg(status: StatusCode, message: impl Into<String>) -> Self {
		Self::Status {
			status,
			body: json!({ "message": message.into() }),
		}
	}

	pub fn status_json(status: StatusCode, body: Value) -> Self {
		Self::Status { status, body }
	}

	pub fn dependency_unavailable() -> Self {
		Self::DependencyUnavailable { request_id: None }
	}

	pub fn internal(err: impl fmt::Display) -> Self {
		Self::Internal {
			message: err.to_string(),
			request_id: None,
		}
	}
}

impl fmt::Display for AppError {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		match self {
			Self::Status { status, body } => write!(f, "HTTP {}: {}", status.as_u16(), body),
			Self::DependencyUnavailable { .. } => write!(f, "Service temporarily unavailable"),
			Self::Internal { message, .. } => write!(f, "Internal server error: {message}"),
		}
	}
}

impl std::error::Error for AppError {}

impl ResponseError for AppError {
	fn status_code(&self) -> StatusCode {
		match self {
			Self::Status { status, .. } => *status,
			Self::DependencyUnavailable { .. } => StatusCode::SERVICE_UNAVAILABLE,
			Self::Internal { .. } => StatusCode::INTERNAL_SERVER_ERROR,
		}
	}

	fn error_response(&self) -> HttpResponse {
		match self {
			Self::Status { status, body } => HttpResponse::build(*status).json(body),
			Self::DependencyUnavailable { request_id } => HttpResponse::ServiceUnavailable().json(json!({
				"message": "Service temporarily unavailable",
				"code": "dependency_unavailable",
				"requestId": request_id.clone().unwrap_or_default(),
			})),
			Self::Internal { message, request_id } => {
				tracing::error!(error = %message, request_id = ?request_id, "Unhandled internal error");
				HttpResponse::InternalServerError().json(json!({
					"message": "Internal server error",
					"code": "internal_error",
					"requestId": request_id.clone().unwrap_or_default(),
				}))
			}
		}
	}
}

impl From<sqlx::Error> for AppError {
	fn from(err: sqlx::Error) -> Self {
		Self::internal(err)
	}
}

impl From<anyhow::Error> for AppError {
	fn from(err: anyhow::Error) -> Self {
		Self::internal(err)
	}
}

impl From<serde_json::Error> for AppError {
	fn from(err: serde_json::Error) -> Self {
		Self::internal(err)
	}
}

pub type AppResult<T> = Result<T, AppError>;