use actix_web::{post, web, HttpResponse, Responder};
use crate::models::response::ApiResponse;
use crate::error::AppError;
use sqlx::{PgPool, Row};
use uuid::Uuid;
use serde::Deserialize;
use chrono::{Utc, NaiveDate};

#[derive(Debug, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct PrimaryIdentityFormData {
    pub first_name: String,
    pub last_name: String,
    pub email: String,
    pub phone: String,
    pub date_of_birth: NaiveDate,
    pub gender: String,
    pub id_type: String,
    pub id_number: String,
    pub id_expiry_date: NaiveDate,
    pub address: String,
    pub city: String,
    pub state: String,
    pub country: String,
    pub postal_code: String,
    pub occupation: String,
    pub employment_type: String,
    pub monthly_income: Option<f64>,
    pub emergency_contact_name: Option<String>,
    pub emergency_contact_phone: Option<String>,
    pub emergency_contact_relationship: Option<String>,
    /// Branch the customer belongs to
    pub branch_id: Option<Uuid>,
}

#[derive(Debug, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CifAccountRequest {
    pub cifid: String,
}

#[utoipa::path(
    post,
    path = "/api/v1/onboarding/generate-cifid",
    responses(
        (status = 200, description = "Generate CIFID", body = ApiResponse<serde_json::Value>)
    ),
    tag = "Onboarding"
)]
#[post("/generate-cifid")]
pub async fn generate_cifid(
    pool: web::Data<PgPool>,
    payload: web::Json<PrimaryIdentityFormData>,
) -> Result<impl Responder, AppError> {
    let p = &payload;
    if let Some(branch_id) = p.branch_id {
        let status: Option<String> = sqlx::query_scalar("SELECT status FROM branches WHERE id = $1")
            .bind(branch_id)
            .fetch_optional(pool.get_ref())
            .await?;
        match status.as_deref() {
            None => return Err(AppError::BadRequest("Selected branch does not exist".to_string())),
            Some("Active") => {}
            Some(_) => return Err(AppError::BadRequest("Selected branch is inactive".to_string())),
        }
    }
    // Same customer resubmitting an onboarding that has not been through KYC yet
    // (e.g. the account step failed): update their details and carry on.
    // Anyone else matching on email, phone or ID number is a duplicate.
    let resumable: Option<Uuid> = sqlx::query_scalar(
        r#"
        SELECT id FROM borrowers
        WHERE lower(email) = lower($1) AND phone = $2 AND id_number = $3 AND kyc_status = 'pending'
        "#,
    )
    .bind(p.email.trim())
    .bind(p.phone.trim())
    .bind(p.id_number.trim())
    .fetch_optional(pool.get_ref())
    .await?;
    if let Some(msg) = crate::handlers::borrower_handler::find_duplicate(
        pool.get_ref(), &p.email, &p.phone, &p.id_number, resumable,
    ).await? {
        return Err(AppError::Conflict(format!(
            "{}. Open them from Borrowers instead of onboarding them again.", msg
        )));
    }

    // Both paths write the same columns, so Borrowers shows exactly what was captured here.
    let sql = if resumable.is_some() {
        r#"
        UPDATE borrowers SET
            first_name = $1, last_name = $2, email = $3, phone = $4, id_number = $5, date_of_birth = $6,
            address = $7, city = $8, country = $9, gender = $10, id_type = $11, id_expiry_date = $12,
            state = $13, postal_code = $14, occupation = $15, employment_type = $16, monthly_income = $17,
            emergency_contact_name = $18, emergency_contact_phone = $19, emergency_contact_relationship = $20,
            branch_id = COALESCE($22, branch_id), updated_at = NOW()
        WHERE id = $21
        RETURNING id, cif_id, first_name, last_name, email, phone, date_of_birth, gender, kyc_status, created_at, branch_id
        "#
    } else {
        r#"
        INSERT INTO borrowers (
            first_name, last_name, email, phone, id_number, date_of_birth, address, city, country,
            gender, id_type, id_expiry_date, state, postal_code, occupation, employment_type,
            monthly_income, emergency_contact_name, emergency_contact_phone, emergency_contact_relationship,
            kyc_status, status, branch_id
        ) VALUES (
            $1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, $18, $19, $20,
            'pending', 'active', $22
        )
        RETURNING id, cif_id, first_name, last_name, email, phone, date_of_birth, gender, kyc_status, created_at, branch_id
        "#
    };
    let b = sqlx::query(sql)
        .bind(p.first_name.trim())
        .bind(p.last_name.trim())
        .bind(p.email.trim())
        .bind(p.phone.trim())
        .bind(p.id_number.trim())
        .bind(p.date_of_birth)
        .bind(&p.address)
        .bind(&p.city)
        .bind(&p.country)
        .bind(&p.gender)
        .bind(&p.id_type)
        .bind(p.id_expiry_date)
        .bind(&p.state)
        .bind(&p.postal_code)
        .bind(&p.occupation)
        .bind(&p.employment_type)
        .bind(p.monthly_income)
        .bind(&p.emergency_contact_name)
        .bind(&p.emergency_contact_phone)
        .bind(&p.emergency_contact_relationship)
        .bind(resumable)
        .bind(p.branch_id)
        .fetch_one(pool.get_ref())
        .await?;

    let cifid: String = b.get("cif_id");
    Ok(HttpResponse::Ok().json(ApiResponse::success(
        serde_json::json!({
            "cifid": cifid,
            "baseCifProfile": {
                "id": b.get::<Uuid, _>("id"),
                "cifid": cifid,
                "firstName": b.get::<String, _>("first_name"),
                "lastName": b.get::<String, _>("last_name"),
                "email": b.get::<String, _>("email"),
                "phone": b.get::<String, _>("phone"),
                "dateOfBirth": b.get::<NaiveDate, _>("date_of_birth"),
                "gender": b.get::<Option<String>, _>("gender"),
                "kycStatus": b.get::<String, _>("kyc_status"),
                "branchId": b.get::<Option<Uuid>, _>("branch_id"),
                "createdAt": b.get::<chrono::DateTime<Utc>, _>("created_at")
            }
        }),
        if resumable.is_some() { "Onboarding resumed for existing customer" } else { "CIFID generated successfully" }
    )))
}

#[utoipa::path(
    post,
    path = "/api/v1/onboarding/savings-account",
    responses(
        (status = 200, description = "Create default savings account", body = ApiResponse<serde_json::Value>)
    ),
    tag = "Onboarding"
)]
#[post("/savings-account")]
pub async fn create_savings(
    pool: web::Data<PgPool>,
    payload: web::Json<CifAccountRequest>,
) -> Result<impl Responder, AppError> {
    let borrower = sqlx::query(
        "SELECT id, first_name, last_name FROM borrowers WHERE cif_id = $1 OR id::text = $1"
    )
    .bind(payload.cifid.trim())
    .fetch_optional(pool.get_ref())
    .await?
    .ok_or_else(|| AppError::NotFound("Borrower profile not found for the given CIFID".to_string()))?;

    let borrower_id = borrower.get::<Uuid, _>("id");
    let first_name = borrower.get::<String, _>("first_name");
    let last_name = borrower.get::<String, _>("last_name");
    let account_name = format!("{} {}", first_name, last_name);

    // Create default savings account
    let mut tx = pool.begin().await?;

    let acc_number = format!("SAV-{}", &Uuid::new_v4().to_string()[..8].to_uppercase());

    // Check if account already exists
    let existing_acc = sqlx::query(
        "SELECT account_number FROM savings_accounts WHERE borrower_id = $1"
    )
    .bind(borrower_id)
    .fetch_optional(&mut *tx)
    .await?;

    let interest_rate = crate::handlers::savings_handler::default_interest_rate(pool.get_ref()).await?;
    let final_acc_number;
    if let Some(row) = existing_acc {
        final_acc_number = row.get::<String, _>("account_number");
    } else {
        sqlx::query(
            "INSERT INTO savings_accounts (account_number, borrower_id, account_type, balance, interest_rate, status) VALUES ($1, $2, 'Ordinary', 0.00, $3, 'Active')"
        )
        .bind(&acc_number)
        .bind(borrower_id)
        .bind(interest_rate)
        .execute(&mut *tx)
        .await?;
        final_acc_number = acc_number;
    }

    tx.commit().await?;

    Ok(HttpResponse::Ok().json(ApiResponse::success(
        serde_json::json!({
            "accountNumber": final_acc_number,
            "accountName": account_name,
            "accountType": "Savings",
            "cifid": payload.cifid,
            "status": "active",
            "createdAt": Utc::now(),
            "balance": 0.00
        }),
        "Savings account created successfully"
    )))
}

#[utoipa::path(
    post,
    path = "/api/v1/onboarding/loan-account",
    responses(
        (status = 200, description = "Create default loan account", body = ApiResponse<serde_json::Value>)
    ),
    tag = "Onboarding"
)]
#[post("/loan-account")]
pub async fn create_loan(
    pool: web::Data<PgPool>,
    payload: web::Json<CifAccountRequest>,
) -> Result<impl Responder, AppError> {
    let borrower = sqlx::query(
        "SELECT id, first_name, last_name FROM borrowers WHERE cif_id = $1 OR id::text = $1"
    )
    .bind(payload.cifid.trim())
    .fetch_optional(pool.get_ref())
    .await?
    .ok_or_else(|| AppError::NotFound("Borrower profile not found for the given CIFID".to_string()))?;

    let borrower_id = borrower.get::<Uuid, _>("id");
    let first_name = borrower.get::<String, _>("first_name");
    let last_name = borrower.get::<String, _>("last_name");
    let account_name = format!("{} {}", first_name, last_name);

    let (kyc_status, created_at): (String, chrono::DateTime<Utc>) =
        sqlx::query_as("SELECT kyc_status, created_at FROM borrowers WHERE id = $1")
            .bind(borrower_id)
            .fetch_one(pool.get_ref())
            .await?;

    // No loan exists until the customer applies, so this is a pre-qualification:
    // a stable facility reference for the customer plus the configured limit.
    let limit: f64 = sqlx::query_scalar::<_, String>(
        "SELECT value FROM system_settings WHERE key = 'default_loan_limit'",
    )
    .fetch_optional(pool.get_ref())
    .await?
    .and_then(|v| v.trim().parse().ok())
    .unwrap_or(5_000_000.0);

    // "LF-" (loan facility), so it is never mistaken for an actual loan number (LN-...)
    let acc_number = format!("LF-{}", &borrower_id.simple().to_string()[..8].to_uppercase());
    let status = if kyc_status == "approved" { "active" } else { "inactive" };

    Ok(HttpResponse::Ok().json(ApiResponse::success(
        serde_json::json!({
            "accountNumber": acc_number,
            "accountName": account_name,
            "accountType": "Loan",
            "cifid": payload.cifid,
            "status": status,
            "createdAt": created_at,
            "availableLimit": limit
        }),
        if status == "active" {
            "Loan facility is active"
        } else {
            "Loan facility pre-qualified; it activates once KYC is approved"
        }
    )))
}
