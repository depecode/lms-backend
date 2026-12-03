use actix_web::{get, post, delete, web, HttpResponse, Responder};
use crate::models::response::ApiResponse;
use crate::error::AppError;
use sqlx::PgPool;
use uuid::Uuid;
use serde::Serialize;
use chrono::{DateTime, Utc};

#[derive(Debug, Serialize, sqlx::FromRow, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct Document {
    pub id: Uuid,
    pub name: String,
    #[serde(rename = "type")]
    pub doc_type: String,
    pub file_type: String,
    pub file_size: i32,
    pub file_url: String,
    pub entity_type: String,
    pub entity_id: Uuid,
    pub uploaded_by: String,
    pub status: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

const MAX_UPLOAD_BYTES: usize = 10 * 1024 * 1024;
const DOC_TYPES: &[&str] = &["KYC", "Collateral", "LoanAgreement", "Insurance", "Financial", "Legal", "Other"];
const ENTITY_TYPES: &[&str] = &["Borrower", "Loan", "Collateral", "Guarantor"];

#[utoipa::path(
    post,
    path = "/api/v1/documents",
    request_body(content_type = "multipart/form-data", description = "Fields: file (required), entityType, entityId, type, name"),
    responses(
        (status = 201, description = "Document uploaded", body = ApiResponse<Document>),
        (status = 400, description = "Missing or invalid fields, or file too large")
    ),
    tag = "Documents"
)]
#[post("")]
pub async fn upload_doc(
    pool: web::Data<PgPool>,
    user: crate::middleware::auth::AuthenticatedUser,
    mut payload: actix_multipart::Multipart,
) -> Result<impl Responder, AppError> {
    use futures::StreamExt;

    let mut entity_type: Option<String> = None;
    let mut entity_id: Option<String> = None;
    let mut doc_type: Option<String> = None;
    let mut name: Option<String> = None;
    let mut file: Option<(String, String, Vec<u8>)> = None; // (file name, mime, bytes)

    while let Some(field) = payload.next().await {
        let mut field = field.map_err(|e| AppError::BadRequest(format!("Invalid upload: {}", e)))?;
        let field_name = field.name().unwrap_or("").to_string();
        let file_name = field.content_disposition().and_then(|cd| cd.get_filename().map(str::to_string));
        let mime = field.content_type().map(|m| m.to_string()).unwrap_or_else(|| "application/octet-stream".to_string());

        let mut bytes = Vec::new();
        while let Some(chunk) = field.next().await {
            let chunk = chunk.map_err(|e| AppError::BadRequest(format!("Invalid upload: {}", e)))?;
            if bytes.len() + chunk.len() > MAX_UPLOAD_BYTES {
                return Err(AppError::BadRequest("File is larger than the 10 MB limit".to_string()));
            }
            bytes.extend_from_slice(&chunk);
        }

        let text = || String::from_utf8_lossy(&bytes).trim().to_string();
        match field_name.as_str() {
            "file" => file = Some((file_name.unwrap_or_else(|| "upload".to_string()), mime, bytes)),
            "entityType" => entity_type = Some(text()),
            "entityId" => entity_id = Some(text()),
            "type" => doc_type = Some(text()),
            "name" => name = Some(text()),
            _ => {}
        }
    }

    let (file_name, mime, bytes) = file.ok_or_else(|| AppError::BadRequest("A file is required".to_string()))?;
    if bytes.is_empty() {
        return Err(AppError::BadRequest("The uploaded file is empty".to_string()));
    }
    let entity_type = crate::error::require_one_of(
        "entity type", &entity_type.ok_or_else(|| AppError::BadRequest("entityType is required".to_string()))?, ENTITY_TYPES)?;
    let entity_id = Uuid::parse_str(&entity_id.unwrap_or_default())
        .map_err(|_| AppError::BadRequest("entityId must be a valid ID".to_string()))?;
    let doc_type = crate::error::require_one_of(
        "document type", doc_type.as_deref().filter(|t| !t.is_empty()).unwrap_or("Other"), DOC_TYPES)?;
    let name = name.filter(|n| !n.is_empty()).unwrap_or_else(|| file_name.clone());

    let id = Uuid::new_v4();
    let file_url = format!("/api/v1/documents/{}/download", id);
    sqlx::query(
        r#"
        INSERT INTO documents (id, name, doc_type, file_type, file_size, file_url, entity_type, entity_id, uploaded_by, status, file_data)
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, 'Pending', $10)
        "#
    )
    .bind(id)
    .bind(&name)
    .bind(&doc_type)
    .bind(&mime)
    .bind(bytes.len() as i32)
    .bind(&file_url)
    .bind(&entity_type)
    .bind(entity_id)
    .bind(&user.email)
    .bind(&bytes)
    .execute(pool.get_ref())
    .await?;

    let doc = sqlx::query_as::<_, Document>(
        "SELECT id, name, doc_type, file_type, file_size, file_url, entity_type, entity_id, uploaded_by, status, created_at, updated_at FROM documents WHERE id = $1"
    )
    .bind(id)
    .fetch_one(pool.get_ref())
    .await?;

    Ok(HttpResponse::Created().json(ApiResponse::success(doc, "Document uploaded successfully")))
}

#[utoipa::path(
    get,
    path = "/api/v1/documents",
    responses(
        (status = 200, description = "Get documents", body = ApiResponse<Vec<Document>>)
    ),
    tag = "Documents"
)]
#[get("")]
pub async fn get_docs(
    pool: web::Data<PgPool>,
) -> Result<impl Responder, AppError> {
    let docs = sqlx::query_as::<_, Document>(
        "SELECT id, name, doc_type, file_type, file_size, file_url, entity_type, entity_id, uploaded_by, status, created_at, updated_at FROM documents ORDER BY created_at DESC"
    )
    .fetch_all(pool.get_ref())
    .await?;

    Ok(HttpResponse::Ok().json(ApiResponse::success(docs, "Documents retrieved successfully")))
}

#[utoipa::path(
    get,
    path = "/api/v1/documents/{entity_type}/{entity_id}",
    responses(
        (status = 200, description = "Get entity documents", body = ApiResponse<Vec<Document>>)
    ),
    tag = "Documents"
)]
#[get("/{entity_type}/{entity_id}")]
pub async fn get_entity_docs(
    pool: web::Data<PgPool>,
    path: web::Path<(String, String)>,
) -> Result<impl Responder, AppError> {
    let (entity_type, entity_id_str) = path.into_inner();
    let entity_id = Uuid::parse_str(&entity_id_str)
        .map_err(|_| AppError::BadRequest("Invalid entity ID format".to_string()))?;

    let docs = sqlx::query_as::<_, Document>(
        "SELECT id, name, doc_type, file_type, file_size, file_url, entity_type, entity_id, uploaded_by, status, created_at, updated_at FROM documents WHERE entity_type = $1 AND entity_id = $2 ORDER BY created_at DESC"
    )
    .bind(&entity_type)
    .bind(entity_id)
    .fetch_all(pool.get_ref())
    .await?;

    Ok(HttpResponse::Ok().json(ApiResponse::success(docs, "Entity documents retrieved successfully")))
}

#[utoipa::path(
    get,
    path = "/api/v1/documents/{id}",
    responses(
        (status = 200, description = "Get document by id", body = ApiResponse<Document>)
    ),
    tag = "Documents"
)]
#[get("/{id}")]
pub async fn get_doc(
    pool: web::Data<PgPool>,
    path: web::Path<String>,
) -> Result<impl Responder, AppError> {
    let id = Uuid::parse_str(&path.into_inner())
        .map_err(|_| AppError::BadRequest("Invalid document ID format".to_string()))?;

    let doc = sqlx::query_as::<_, Document>(
        "SELECT id, name, doc_type, file_type, file_size, file_url, entity_type, entity_id, uploaded_by, status, created_at, updated_at FROM documents WHERE id = $1"
    )
    .bind(id)
    .fetch_optional(pool.get_ref())
    .await?
    .ok_or_else(|| AppError::NotFound("Document not found".to_string()))?;

    Ok(HttpResponse::Ok().json(ApiResponse::success(doc, "Document details retrieved successfully")))
}

#[utoipa::path(
    post,
    path = "/api/v1/documents/{id}/verify",
    responses(
        (status = 200, description = "Verify document", body = ApiResponse<Document>)
    ),
    tag = "Documents"
)]
#[post("/{id}/verify")]
pub async fn verify_doc(
    pool: web::Data<PgPool>,
    path: web::Path<String>,
) -> Result<impl Responder, AppError> {
    let id = Uuid::parse_str(&path.into_inner())
        .map_err(|_| AppError::BadRequest("Invalid document ID format".to_string()))?;

    let doc = sqlx::query_as::<_, Document>(
        "UPDATE documents SET status = 'Approved', updated_at = NOW() WHERE id = $1 RETURNING id, name, doc_type, file_type, file_size, file_url, entity_type, entity_id, uploaded_by, status, created_at, updated_at"
    )
    .bind(id)
    .fetch_optional(pool.get_ref())
    .await?
    .ok_or_else(|| AppError::NotFound("Document not found".to_string()))?;

    Ok(HttpResponse::Ok().json(ApiResponse::success(doc, "Document verified successfully")))
}

#[utoipa::path(
    get,
    path = "/api/v1/documents/{id}/download",
    responses(
        (status = 200, description = "Download document")
    ),
    tag = "Documents"
)]
#[get("/{id}/download")]
pub async fn download_doc(
    pool: web::Data<PgPool>,
    path: web::Path<String>,
) -> Result<impl Responder, AppError> {
    let id = Uuid::parse_str(&path.into_inner())
        .map_err(|_| AppError::BadRequest("Invalid document ID format".to_string()))?;

    let doc = sqlx::query_as::<_, Document>(
        "SELECT id, name, doc_type, file_type, file_size, file_url, entity_type, entity_id, uploaded_by, status, created_at, updated_at FROM documents WHERE id = $1"
    )
    .bind(id)
    .fetch_optional(pool.get_ref())
    .await?
    .ok_or_else(|| AppError::NotFound("Document not found".to_string()))?;

    let data: Option<Vec<u8>> = sqlx::query_scalar("SELECT file_data FROM documents WHERE id = $1")
        .bind(id)
        .fetch_one(pool.get_ref())
        .await?;
    let data = data.ok_or_else(|| AppError::NotFound("No file is stored for this document".to_string()))?;

    let safe_name = doc.name.replace(['"', '\\', '\r', '\n'], "_");
    Ok(HttpResponse::Ok()
        .content_type(doc.file_type.as_str())
        .insert_header(("Content-Disposition", format!("attachment; filename=\"{}\"", safe_name)))
        .body(data))
}

#[utoipa::path(
    get,
    path = "/api/v1/documents/{id}/versions",
    responses(
        (status = 200, description = "Get document versions", body = ApiResponse<serde_json::Value>)
    ),
    tag = "Documents"
)]
#[get("/{id}/versions")]
pub async fn get_doc_versions(
    pool: web::Data<PgPool>,
    path: web::Path<String>,
) -> Result<impl Responder, AppError> {
    let id = Uuid::parse_str(&path.into_inner())
        .map_err(|_| AppError::BadRequest("Invalid document ID format".to_string()))?;

    let doc = sqlx::query_as::<_, Document>(
        "SELECT id, name, doc_type, file_type, file_size, file_url, entity_type, entity_id, uploaded_by, status, created_at, updated_at FROM documents WHERE id = $1"
    )
    .bind(id)
    .fetch_optional(pool.get_ref())
    .await?
    .ok_or_else(|| AppError::NotFound("Document not found".to_string()))?;

    // Since we don't track multiple version entities, return version 1.0 based on current record
    let version_history = serde_json::json!([
        {
            "version": "1.0",
            "name": doc.name,
            "fileSize": doc.file_size,
            "uploadedBy": doc.uploaded_by,
            "uploadedAt": doc.created_at,
            "status": doc.status
        }
    ]);

    Ok(HttpResponse::Ok().json(ApiResponse::success(version_history, "Document versions retrieved successfully")))
}

#[utoipa::path(
    delete,
    path = "/api/v1/documents/{id}",
    responses(
        (status = 200, description = "Delete document", body = ApiResponse<serde_json::Value>)
    ),
    tag = "Documents"
)]
#[delete("/{id}")]
pub async fn delete_doc(
    pool: web::Data<PgPool>,
    path: web::Path<String>,
) -> Result<impl Responder, AppError> {
    let id = Uuid::parse_str(&path.into_inner())
        .map_err(|_| AppError::BadRequest("Invalid document ID format".to_string()))?;

    let result = sqlx::query("DELETE FROM documents WHERE id = $1")
        .bind(id)
        .execute(pool.get_ref())
        .await?;

    if result.rows_affected() == 0 {
        return Err(AppError::NotFound("Document not found".to_string()));
    }

    Ok(HttpResponse::Ok().json(ApiResponse::<()>::message("Document deleted successfully")))
}
