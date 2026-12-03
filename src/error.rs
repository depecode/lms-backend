use actix_web::{http::StatusCode, HttpResponse, ResponseError};
use std::fmt;
use crate::models::response::ApiResponse;

#[derive(Debug)]
pub enum AppError {
    Database(sqlx::Error),
    Jwt(jsonwebtoken::errors::Error),
    Unauthorized(String),
    NotFound(String),
    BadRequest(String),
    /// The request clashes with existing data (409)
    Conflict(String),
    Internal(String),
}

impl fmt::Display for AppError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AppError::Database(err) => write!(f, "Database error: {}", err),
            AppError::Jwt(err) => write!(f, "Authentication token error: {}", err),
            AppError::Unauthorized(msg) => write!(f, "Unauthorized access: {}", msg),
            AppError::NotFound(msg) => write!(f, "Resource not found: {}", msg),
            AppError::BadRequest(msg) => write!(f, "Invalid request: {}", msg),
            AppError::Conflict(msg) => write!(f, "{}", msg),
            AppError::Internal(msg) => write!(f, "Internal server error: {}", msg),
        }
    }
}

impl ResponseError for AppError {
    fn status_code(&self) -> StatusCode {
        match self {
            AppError::Database(sqlx::Error::RowNotFound) => StatusCode::NOT_FOUND,
            AppError::Database(sqlx::Error::Database(db)) => match db.code().as_deref() {
                // unique_violation / foreign_key_violation: conflicts with existing data
                Some("23505") | Some("23503") => StatusCode::CONFLICT,
                // check_violation / not_null_violation / invalid_text_representation
                Some("23514") | Some("23502") | Some("22P02") => StatusCode::BAD_REQUEST,
                _ => StatusCode::INTERNAL_SERVER_ERROR,
            },
            AppError::Database(_) => StatusCode::INTERNAL_SERVER_ERROR,
            AppError::Jwt(_) => StatusCode::UNAUTHORIZED,
            AppError::Unauthorized(_) => StatusCode::UNAUTHORIZED,
            AppError::NotFound(_) => StatusCode::NOT_FOUND,
            AppError::BadRequest(_) => StatusCode::BAD_REQUEST,
            AppError::Conflict(_) => StatusCode::CONFLICT,
            AppError::Internal(_) => StatusCode::INTERNAL_SERVER_ERROR,
        }
    }

    fn error_response(&self) -> HttpResponse {
        let status = self.status_code();
        let message = match self {
            AppError::Database(sqlx::Error::RowNotFound) => "Resource not found".to_string(),
            AppError::Database(sqlx::Error::Database(db)) => match db.code().as_deref() {
                Some("23505") => format!("A record with these details already exists ({})", db.constraint().unwrap_or("unique constraint")),
                Some("23503") => format!("This record is referenced by or references other data and cannot be changed ({})", db.constraint().unwrap_or("foreign key")),
                Some("23514") => format!("Invalid value: violates {}", db.constraint().unwrap_or("check constraint")),
                _ => self.to_string(),
            },
            _ => self.to_string(),
        };
        if status.is_server_error() {
            log::error!("{}", self);
        }
        HttpResponse::build(status).json(ApiResponse::<()>::error(&message))
    }
}

impl From<sqlx::Error> for AppError {
    fn from(err: sqlx::Error) -> Self {
        AppError::Database(err)
    }
}

impl From<jsonwebtoken::errors::Error> for AppError {
    fn from(err: jsonwebtoken::errors::Error) -> Self {
        AppError::Jwt(err)
    }
}

/// Validate that `value` is one of `allowed`, returning it as an owned String.
/// Used instead of silently replacing unknown values with a default.
pub fn require_one_of(field: &str, value: &str, allowed: &[&str]) -> Result<String, AppError> {
    if allowed.contains(&value) {
        Ok(value.to_string())
    } else {
        Err(AppError::BadRequest(format!(
            "Invalid {} '{}'. Allowed values: {}",
            field,
            value,
            allowed.join(", ")
        )))
    }
}
