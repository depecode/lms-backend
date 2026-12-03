use actix_web::{dev::Payload, Error, FromRequest, HttpRequest};
use futures::future::{ready, Ready};
use crate::auth::jwt::{decode_jwt, Claims};
use uuid::Uuid;

pub struct AuthenticatedUser {
    pub id: Uuid,
    pub email: String,
}

impl FromRequest for AuthenticatedUser {
    type Error = Error;
    type Future = Ready<Result<AuthenticatedUser, Error>>;
    // No config
    // type Config = ();

    fn from_request(req: &HttpRequest, _: &mut Payload) -> Self::Future {
        // read Authorization header
        let header = req
            .headers()
            .get(actix_web::http::header::AUTHORIZATION)
            .and_then(|hv| hv.to_str().ok())
            .unwrap_or("");

        if !header.starts_with("Bearer ") {
            return ready(Err(actix_web::error::ErrorUnauthorized("Missing or malformed auth header")));
        }

        let token = &header[7..];

        match decode_jwt(token) {
            Ok(token_data) => {
                let claims: Claims = token_data.claims;
                ready(Ok(AuthenticatedUser {
                    id: claims.sub,
                    email: claims.email,
                }))
            }
            Err(_) => ready(Err(actix_web::error::ErrorUnauthorized("Invalid token"))),
        }
    }
}

/// Endpoints under /api and /api/v1 that may be called without a token.
fn is_public_path(path: &str) -> bool {
    let rest = path
        .strip_prefix("/api/v1")
        .or_else(|| path.strip_prefix("/api"))
        .unwrap_or(path)
        .trim_end_matches('/');
    matches!(rest, "/auth/login" | "/auth/refresh" | "/health")
}

/// Middleware that rejects requests without a valid `Authorization: Bearer <jwt>`
/// header, except for the public endpoints above and CORS preflight requests.
pub async fn require_auth(
    req: actix_web::dev::ServiceRequest,
    next: actix_web::middleware::Next<impl actix_web::body::MessageBody + 'static>,
) -> Result<actix_web::dev::ServiceResponse<impl actix_web::body::MessageBody>, Error> {
    use actix_web::HttpResponse;
    use crate::models::response::ApiResponse;

    if req.method() == actix_web::http::Method::OPTIONS || is_public_path(req.path()) {
        return Ok(next.call(req).await?.map_into_left_body());
    }

    let user_id = req
        .headers()
        .get(actix_web::http::header::AUTHORIZATION)
        .and_then(|hv| hv.to_str().ok())
        .and_then(|h| h.strip_prefix("Bearer "))
        .and_then(|token| decode_jwt(token).ok())
        .map(|data| data.claims.sub);

    let Some(user_id) = user_id else {
        let resp = HttpResponse::Unauthorized()
            .json(ApiResponse::<()>::error("Unauthorized access: missing or invalid token"));
        return Ok(req.into_response(resp).map_into_right_body());
    };

    // Collected before the request is consumed, used for the audit trail below.
    let audit = audit_entry(req.method(), req.path());
    let ip = req.connection_info().realip_remote_addr().map(|a| a.to_string());
    let pool = req.app_data::<actix_web::web::Data<sqlx::PgPool>>().cloned();

    let res = next.call(req).await?;

    if let (Some((action, entity_type, entity_id)), Some(pool)) = (audit, pool) {
        if res.status().is_success() {
            actix_web::rt::spawn(async move {
                if let Err(e) = crate::db::create_audit_log(
                    pool.get_ref(), Some(user_id), &action, Some(&entity_type), entity_id,
                    None, None, ip.as_deref(),
                ).await {
                    eprintln!("WARNING: could not write audit log: {}", e);
                }
            });
        }
    }

    Ok(res.map_into_left_body())
}

/// Describe a state-changing API request for the audit trail: (action, entity type, entity id).
/// Reads (GET) are not recorded. Branch changes write their own, more detailed entries.
fn audit_entry(method: &actix_web::http::Method, path: &str) -> Option<(String, String, Option<Uuid>)> {
    use actix_web::http::Method;
    let verb = match *method {
        Method::POST => "Create",
        Method::PUT | Method::PATCH => "Update",
        Method::DELETE => "Delete",
        _ => return None,
    };
    let rest = path
        .strip_prefix("/api/v1")
        .or_else(|| path.strip_prefix("/api"))
        .unwrap_or(path);
    if rest.starts_with("/auth/") || rest.starts_with("/settings/branches") {
        return None;
    }
    let segments: Vec<&str> = rest.split('/').filter(|s| !s.is_empty()).collect();
    let module = *segments.first()?;
    let entity_id = segments.iter().find_map(|s| Uuid::parse_str(s).ok());

    // A trailing word after the id names the action itself: /loans/{id}/approve -> "Approve"
    let named = segments
        .iter()
        .skip(1)
        .rev()
        .find(|s| Uuid::parse_str(s).is_err() && !s.chars().all(|c| c.is_ascii_digit()))
        .filter(|_| *method == Method::POST && segments.len() > 1);
    let action = match named {
        Some(word) => title_case(word),
        None => verb.to_string(),
    };
    Some((action, title_case(module), entity_id))
}

fn title_case(raw: &str) -> String {
    raw.split(['-', '_'])
        .filter(|w| !w.is_empty())
        .map(|w| {
            let mut c = w.chars();
            c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
        })
        .collect::<Vec<_>>()
        .join(" ")
}
