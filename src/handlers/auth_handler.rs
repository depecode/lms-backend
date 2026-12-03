use actix_web::{get, post, web, HttpResponse, Responder};
use serde::Deserialize;
use uuid::Uuid;
use sqlx::{PgPool, Row};
use crate::auth::jwt::create_jwt;
use crate::models::response::ApiResponse;
use crate::error::AppError;
use utoipa::ToSchema;

/// Hash a password for storage (bcrypt).
pub fn hash_password(password: &str) -> Result<String, AppError> {
    bcrypt::hash(password, bcrypt::DEFAULT_COST)
        .map_err(|e| AppError::Internal(format!("Failed to hash password: {}", e)))
}

/// Verify a password against a stored hash. Accepts bcrypt hashes, plus the
/// legacy `hashed_<password>` format written by earlier versions so existing
/// accounts keep working.
pub fn verify_password(password: &str, stored: &str) -> bool {
    if stored.starts_with("$2") {
        bcrypt::verify(password, stored).unwrap_or(false)
    } else if let Some(legacy) = stored.strip_prefix("hashed_") {
        legacy == password
    } else {
        false
    }
}

#[derive(Deserialize, ToSchema)]
pub struct LoginRequest {
    pub email: String,
    pub password: String,
}

#[utoipa::path(
    post,
    path = "/api/v1/auth/login",
    request_body = LoginRequest,
    responses(
        (status = 200, description = "Login successful", body = ApiResponse<serde_json::Value>),
        (status = 401, description = "Invalid credentials", body = ApiResponse<serde_json::Value>)
    )
)]
#[post("/login")]
pub async fn login(
    pool: web::Data<PgPool>,
    payload: web::Json<LoginRequest>,
) -> Result<impl Responder, AppError> {
    let user = sqlx::query("SELECT id, email, first_name, last_name, role, password_hash, status FROM users WHERE email = $1")
        .bind(&payload.email)
        .fetch_optional(pool.get_ref())
        .await?;

    match user {
        Some(row) => {
            let user_id: Uuid = row.get("id");
            let email: String = row.get("email");
            let first_name: String = row.get("first_name");
            let last_name: String = row.get("last_name");
            let role: String = row.get("role");
            let password_hash: String = row.get("password_hash");
            let status: String = row.get("status");

            if status != "Active" {
                return Err(AppError::Unauthorized("User account is inactive".to_string()));
            }

            if !verify_password(&payload.password, &password_hash) {
                return Err(AppError::Unauthorized("Invalid credentials".to_string()));
            }

            let token = create_jwt(user_id, &email)?;
            
            Ok(HttpResponse::Ok().json(ApiResponse::success(
                serde_json::json!({
                    "accessToken": token,
                    "refreshToken": "refresh_token_stub",
                    "expiresIn": 3600,
                    "user": {
                        "id": user_id,
                        "name": format!("{} {}", first_name, last_name),
                        "email": email,
                        "role": role.to_lowercase(),
                        "branch": "Main Branch",
                        "permissions": [
                            "view_borrowers",
                            "create_loans",
                            "approve_loans",
                            "view_reports",
                            "manage_settings"
                        ]
                    }
                }),
                "Login successful"
            )))
        }
        None => Err(AppError::Unauthorized("Invalid credentials".to_string())),
    }
}

#[utoipa::path(
    post,
    path = "/api/v1/auth/refresh",
    responses(
        (status = 200, description = "Token refreshed successfully", body = ApiResponse<serde_json::Value>)
    )
)]
#[post("/refresh")]
pub async fn refresh() -> impl Responder {
    HttpResponse::Ok().json(ApiResponse::success(
        serde_json::json!({
            "accessToken": "new_access_token_stub",
            "expiresIn": 3600
        }),
        "Token refreshed successfully"
    ))
}

#[utoipa::path(
    get,
    path = "/api/v1/auth/profile",
    responses(
        (status = 200, description = "Profile retrieved successfully", body = ApiResponse<serde_json::Value>)
    )
)]
#[get("/profile")]
pub async fn profile(
    pool: web::Data<PgPool>,
    user: crate::middleware::auth::AuthenticatedUser,
) -> Result<impl Responder, AppError> {
    let row = sqlx::query(
        "SELECT id, email, first_name, last_name, role, phone, created_at FROM users WHERE id = $1",
    )
    .bind(user.id)
    .fetch_optional(pool.get_ref())
    .await?
    .ok_or_else(|| AppError::NotFound("User not found".to_string()))?;

    let first_name: String = row.get("first_name");
    let last_name: String = row.get("last_name");
    let role: String = row.get("role");
    let created_at: chrono::DateTime<chrono::Utc> = row.get("created_at");

    Ok(HttpResponse::Ok().json(ApiResponse::success(
        serde_json::json!({
            "id": row.get::<Uuid, _>("id"),
            "name": format!("{} {}", first_name, last_name),
            "email": row.get::<String, _>("email"),
            "phone": row.get::<Option<String>, _>("phone"),
            "role": role.to_lowercase(),
            "branch": "Main Branch",
            "joinDate": created_at.format("%Y-%m-%d").to_string(),
            "permissions": [
                "view_borrowers",
                "create_loans",
                "approve_loans",
                "view_reports",
                "export_data",
                "manage_settings"
            ]
        }),
        "Profile retrieved successfully"
    )))
}

#[utoipa::path(
    post,
    path = "/api/v1/auth/logout",
    responses(
        (status = 200, description = "Logged out successfully", body = ApiResponse<serde_json::Value>)
    )
)]
#[post("/logout")]
pub async fn logout() -> impl Responder {
    HttpResponse::Ok().json(ApiResponse::<()>::message("Logged out successfully"))
}
