use actix_web::{get, post, patch, delete, web, HttpResponse, Responder};
use crate::models::response::ApiResponse;
use crate::error::AppError;
use sqlx::PgPool;
use uuid::Uuid;
use serde::{Serialize, Deserialize};
use chrono::{DateTime, Utc, NaiveDate};

#[derive(Debug, Serialize, sqlx::FromRow, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct Borrower {
    pub id: Uuid,
    /// Permanent customer number, assigned on creation (shared with onboarding)
    pub cif_id: String,
    pub first_name: String,
    pub last_name: String,
    pub email: String,
    pub phone: String,
    pub id_number: String,
    pub date_of_birth: NaiveDate,
    pub address: Option<String>,
    pub city: Option<String>,
    pub country: Option<String>,
    pub kyc_status: String,
    pub status: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub branch_id: Option<Uuid>,
    pub gender: Option<String>,
    pub id_type: Option<String>,
    pub id_expiry_date: Option<NaiveDate>,
    pub state: Option<String>,
    pub postal_code: Option<String>,
    pub occupation: Option<String>,
    pub employment_type: Option<String>,
    pub monthly_income: Option<f64>,
    pub emergency_contact_name: Option<String>,
    pub emergency_contact_phone: Option<String>,
    pub emergency_contact_relationship: Option<String>,
}

#[derive(Debug, Serialize, sqlx::FromRow, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct BorrowerGroupMinimal {
    pub id: Uuid,
    pub name: String,
    pub description: Option<String>,
    pub status: String,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Serialize, sqlx::FromRow, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct GuarantorMinimal {
    pub id: Uuid,
    pub name: String,
    pub phone: String,
    pub email: String,
    pub status: String,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateBorrowerRequest {
    pub first_name: String,
    pub last_name: String,
    pub email: String,
    pub phone: String,
    pub id_number: String,
    pub date_of_birth: NaiveDate,
    pub address: Option<String>,
    pub city: Option<String>,
    pub country: Option<String>,
    pub branch_id: Option<Uuid>,
    #[serde(flatten)]
    pub kyc: KycDetails,
}

#[derive(Debug, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpdateBorrowerRequest {
    pub first_name: Option<String>,
    pub last_name: Option<String>,
    pub email: Option<String>,
    pub phone: Option<String>,
    pub id_number: Option<String>,
    pub date_of_birth: Option<NaiveDate>,
    pub address: Option<String>,
    pub city: Option<String>,
    pub country: Option<String>,
    pub kyc_status: Option<String>,
    pub status: Option<String>,
    pub branch_id: Option<Uuid>,
    #[serde(flatten)]
    pub kyc: KycDetails,
}

/// The extra KYC details onboarding collects; editable from the Borrowers module too.
#[derive(Debug, Default, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct KycDetails {
    pub gender: Option<String>,
    pub id_type: Option<String>,
    pub id_expiry_date: Option<NaiveDate>,
    pub state: Option<String>,
    pub postal_code: Option<String>,
    pub occupation: Option<String>,
    pub employment_type: Option<String>,
    pub monthly_income: Option<f64>,
    pub emergency_contact_name: Option<String>,
    pub emergency_contact_phone: Option<String>,
    pub emergency_contact_relationship: Option<String>,
}

/// Explain which of email / phone / ID number already belongs to another
/// customer (ignoring `exclude`), so both borrower creation and onboarding
/// refuse duplicates with the same clear message.
pub(crate) async fn find_duplicate(
    pool: &PgPool,
    email: &str,
    phone: &str,
    id_number: &str,
    exclude: Option<Uuid>,
) -> Result<Option<String>, AppError> {
    let row: Option<(String, String, String, String, String, String)> = sqlx::query_as(
        r#"
        SELECT cif_id, first_name || ' ' || last_name, email, phone, id_number,
               CASE WHEN lower(email) = lower($1) THEN 'email'
                    WHEN phone = $2 THEN 'phone number'
                    ELSE 'ID number' END
        FROM borrowers
        WHERE (lower(email) = lower($1) OR phone = $2 OR id_number = $3)
          AND ($4::uuid IS NULL OR id <> $4)
        LIMIT 1
        "#,
    )
    .bind(email.trim())
    .bind(phone.trim())
    .bind(id_number.trim())
    .bind(exclude)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|(cif, name, _, _, _, field)| {
        format!("A customer with this {} already exists: {} ({})", field, name, cif)
    }))
}

#[utoipa::path(
    get,
    path = "/api/v1/borrowers",
    responses(
        (status = 200, description = "List borrowers", body = ApiResponse<Vec<Borrower>>)
    ),
    tag = "Borrowers"
)]
#[get("")]
pub async fn list_borrowers(
    pool: web::Data<PgPool>,
) -> Result<impl Responder, AppError> {
    let borrowers = sqlx::query_as::<_, Borrower>(
        r#"
        SELECT 
            id, cif_id, first_name, last_name, email, phone, id_number, date_of_birth, 
            address, city, country, kyc_status, status, created_at, updated_at,
            branch_id, gender, id_type, id_expiry_date, state, postal_code, occupation,
            employment_type, monthly_income::float8 AS monthly_income,
            emergency_contact_name, emergency_contact_phone, emergency_contact_relationship
        FROM borrowers
        ORDER BY created_at DESC
        "#,
    )
    .fetch_all(pool.get_ref())
    .await?;

    Ok(HttpResponse::Ok().json(ApiResponse::success(borrowers, "Borrowers retrieved successfully")))
}

#[utoipa::path(
    post,
    path = "/api/v1/borrowers",
    responses(
        (status = 201, description = "Borrower created successfully", body = ApiResponse<Borrower>)
    ),
    tag = "Borrowers"
)]
#[post("")]
pub async fn create_borrower(
    pool: web::Data<PgPool>,
    payload: web::Json<CreateBorrowerRequest>,
) -> Result<impl Responder, AppError> {
    if let Some(msg) = find_duplicate(pool.get_ref(), &payload.email, &payload.phone, &payload.id_number, None).await? {
        return Err(AppError::Conflict(msg));
    }

    let id = sqlx::query_scalar::<_, Uuid>(
        r#"
        INSERT INTO borrowers (
            first_name, last_name, email, phone, id_number, date_of_birth, address, city, country, kyc_status, status, branch_id,
            gender, id_type, id_expiry_date, state, postal_code, occupation, employment_type, monthly_income,
            emergency_contact_name, emergency_contact_phone, emergency_contact_relationship
        ) VALUES (
            $1, $2, $3, $4, $5, $6, $7, $8, $9, 'pending', 'active', $10,
            $11, $12, $13, $14, $15, $16, $17, $18, $19, $20, $21
        ) RETURNING id
        "#
    )
    .bind(&payload.first_name)
    .bind(&payload.last_name)
    .bind(&payload.email)
    .bind(&payload.phone)
    .bind(&payload.id_number)
    .bind(payload.date_of_birth)
    // address/city/country are optional in the API but NOT NULL in the schema
    .bind(payload.address.clone().unwrap_or_default())
    .bind(payload.city.clone().unwrap_or_default())
    .bind(payload.country.clone().unwrap_or_default())
    .bind(payload.branch_id)
    .bind(&payload.kyc.gender)
    .bind(&payload.kyc.id_type)
    .bind(payload.kyc.id_expiry_date)
    .bind(&payload.kyc.state)
    .bind(&payload.kyc.postal_code)
    .bind(&payload.kyc.occupation)
    .bind(&payload.kyc.employment_type)
    .bind(payload.kyc.monthly_income)
    .bind(&payload.kyc.emergency_contact_name)
    .bind(&payload.kyc.emergency_contact_phone)
    .bind(&payload.kyc.emergency_contact_relationship)
    .fetch_one(pool.get_ref())
    .await?;

    let borrower = sqlx::query_as::<_, Borrower>(
        r#"
        SELECT 
            id, cif_id, first_name, last_name, email, phone, id_number, date_of_birth, 
            address, city, country, kyc_status, status, created_at, updated_at,
            branch_id, gender, id_type, id_expiry_date, state, postal_code, occupation,
            employment_type, monthly_income::float8 AS monthly_income,
            emergency_contact_name, emergency_contact_phone, emergency_contact_relationship
        FROM borrowers
        WHERE id = $1
        "#,
    )
    .bind(id)
    .fetch_one(pool.get_ref())
    .await?;

    Ok(HttpResponse::Created().json(ApiResponse::success(borrower, "Borrower created successfully")))
}

#[utoipa::path(
    get,
    path = "/api/v1/borrowers/{id}",
    params(
        ("id" = String, Path, description = "Borrower ID")
    ),
    responses(
        (status = 200, description = "Borrower details retrieved successfully", body = ApiResponse<Borrower>)
    ),
    tag = "Borrowers"
)]
#[get("/{id}")]
pub async fn get_borrower(
    pool: web::Data<PgPool>,
    path: web::Path<String>,
) -> Result<impl Responder, AppError> {
    let id = Uuid::parse_str(&path.into_inner())
        .map_err(|_| AppError::BadRequest("Invalid borrower ID format".to_string()))?;

    let borrower = sqlx::query_as::<_, Borrower>(
        r#"
        SELECT 
            id, cif_id, first_name, last_name, email, phone, id_number, date_of_birth, 
            address, city, country, kyc_status, status, created_at, updated_at,
            branch_id, gender, id_type, id_expiry_date, state, postal_code, occupation,
            employment_type, monthly_income::float8 AS monthly_income,
            emergency_contact_name, emergency_contact_phone, emergency_contact_relationship
        FROM borrowers
        WHERE id = $1
        "#,
    )
    .bind(id)
    .fetch_optional(pool.get_ref())
    .await?
    .ok_or_else(|| AppError::NotFound("Borrower not found".to_string()))?;

    Ok(HttpResponse::Ok().json(ApiResponse::success(borrower, "Borrower details retrieved successfully")))
}

#[utoipa::path(
    patch,
    path = "/api/v1/borrowers/{id}",
    params(
        ("id" = String, Path, description = "Borrower ID")
    ),
    responses(
        (status = 200, description = "Borrower updated successfully", body = ApiResponse<Borrower>)
    ),
    tag = "Borrowers"
)]
#[patch("/{id}")]
pub async fn update_borrower(
    pool: web::Data<PgPool>,
    path: web::Path<String>,
    payload: web::Json<UpdateBorrowerRequest>,
) -> Result<impl Responder, AppError> {
    let id = Uuid::parse_str(&path.into_inner())
        .map_err(|_| AppError::BadRequest("Invalid borrower ID format".to_string()))?;

    let mut tx = pool.begin().await?;

    let existing = sqlx::query_as::<_, Borrower>(
        r#"
        SELECT 
            id, cif_id, first_name, last_name, email, phone, id_number, date_of_birth, 
            address, city, country, kyc_status, status, created_at, updated_at,
            branch_id, gender, id_type, id_expiry_date, state, postal_code, occupation,
            employment_type, monthly_income::float8 AS monthly_income,
            emergency_contact_name, emergency_contact_phone, emergency_contact_relationship
        FROM borrowers
        WHERE id = $1 FOR UPDATE
        "#,
    )
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| AppError::NotFound("Borrower not found".to_string()))?;

    let first_name = payload.first_name.as_ref().unwrap_or(&existing.first_name);
    let last_name = payload.last_name.as_ref().unwrap_or(&existing.last_name);
    let email = payload.email.as_ref().unwrap_or(&existing.email);
    let phone = payload.phone.as_ref().unwrap_or(&existing.phone);
    let id_number = payload.id_number.as_ref().unwrap_or(&existing.id_number);
    let date_of_birth = payload.date_of_birth.unwrap_or(existing.date_of_birth);
    let address = payload.address.as_ref().or(existing.address.as_ref());
    let city = payload.city.as_ref().or(existing.city.as_ref());
    let country = payload.country.as_ref().or(existing.country.as_ref());
    let kyc_status = payload.kyc_status.as_ref().unwrap_or(&existing.kyc_status);
    if let Some(msg) = find_duplicate(pool.get_ref(), email, phone, id_number, Some(id)).await? {
        return Err(AppError::Conflict(msg));
    }
    let k = &payload.kyc;
    let status = payload.status.as_ref().unwrap_or(&existing.status);

    let updated = sqlx::query_as::<_, Borrower>(
        r#"
        UPDATE borrowers SET
            first_name = $1, last_name = $2, email = $3, phone = $4, id_number = $5,
            date_of_birth = $6, address = $7, city = $8, country = $9, kyc_status = $10, status = $11,
            branch_id = $13,
            gender = $14, id_type = $15, id_expiry_date = $16, state = $17, postal_code = $18,
            occupation = $19, employment_type = $20, monthly_income = $21,
            emergency_contact_name = $22, emergency_contact_phone = $23, emergency_contact_relationship = $24,
            updated_at = NOW()
        WHERE id = $12
        RETURNING
            id, cif_id, first_name, last_name, email, phone, id_number, date_of_birth, 
            address, city, country, kyc_status, status, created_at, updated_at,
            branch_id, gender, id_type, id_expiry_date, state, postal_code, occupation,
            employment_type, monthly_income::float8 AS monthly_income,
            emergency_contact_name, emergency_contact_phone, emergency_contact_relationship
        "#
    )
    .bind(first_name)
    .bind(last_name)
    .bind(email)
    .bind(phone)
    .bind(id_number)
    .bind(date_of_birth)
    .bind(address)
    .bind(city)
    .bind(country)
    .bind(kyc_status)
    .bind(status)
    .bind(id)
    .bind(payload.branch_id.or(existing.branch_id))
    .bind(k.gender.as_ref().or(existing.gender.as_ref()))
    .bind(k.id_type.as_ref().or(existing.id_type.as_ref()))
    .bind(k.id_expiry_date.or(existing.id_expiry_date))
    .bind(k.state.as_ref().or(existing.state.as_ref()))
    .bind(k.postal_code.as_ref().or(existing.postal_code.as_ref()))
    .bind(k.occupation.as_ref().or(existing.occupation.as_ref()))
    .bind(k.employment_type.as_ref().or(existing.employment_type.as_ref()))
    .bind(k.monthly_income.or(existing.monthly_income))
    .bind(k.emergency_contact_name.as_ref().or(existing.emergency_contact_name.as_ref()))
    .bind(k.emergency_contact_phone.as_ref().or(existing.emergency_contact_phone.as_ref()))
    .bind(k.emergency_contact_relationship.as_ref().or(existing.emergency_contact_relationship.as_ref()))
    .fetch_one(&mut *tx)
    .await?;

    tx.commit().await?;

    Ok(HttpResponse::Ok().json(ApiResponse::success(updated, "Borrower updated successfully")))
}

#[utoipa::path(
    get,
    path = "/api/v1/borrowers/groups",
    responses(
        (status = 200, description = "Borrower groups retrieved successfully", body = ApiResponse<Vec<BorrowerGroupMinimal>>)
    ),
    tag = "Borrowers"
)]
#[get("/groups")]
pub async fn list_groups(
    pool: web::Data<PgPool>,
) -> Result<impl Responder, AppError> {
    let groups = sqlx::query_as::<_, BorrowerGroupMinimal>(
        r#"
        SELECT id, name, description, status, created_at
        FROM borrower_groups
        ORDER BY name ASC
        "#,
    )
    .fetch_all(pool.get_ref())
    .await?;

    Ok(HttpResponse::Ok().json(ApiResponse::success(groups, "Borrower groups retrieved successfully")))
}

#[utoipa::path(
    get,
    path = "/api/v1/borrowers/guarantors",
    responses(
        (status = 200, description = "Guarantors retrieved successfully", body = ApiResponse<Vec<GuarantorMinimal>>)
    ),
    tag = "Borrowers"
)]
#[get("/guarantors")]
pub async fn list_guarantors(
    pool: web::Data<PgPool>,
) -> Result<impl Responder, AppError> {
    let guarantors = sqlx::query_as::<_, GuarantorMinimal>(
        r#"
        SELECT id, name, phone, email, status, created_at
        FROM guarantors
        ORDER BY name ASC
        "#,
    )
    .fetch_all(pool.get_ref())
    .await?;

    Ok(HttpResponse::Ok().json(ApiResponse::success(guarantors, "Guarantors retrieved successfully")))
}


#[derive(Debug, Serialize, sqlx::FromRow, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct BorrowerSavingsAccount {
    pub id: Uuid,
    pub account_number: String,
    pub account_type: String,
    pub balance: f64,
    pub interest_rate: f64,
    pub status: String,
    pub opened_date: DateTime<Utc>,
    pub last_transaction_date: Option<DateTime<Utc>>,
}

#[derive(Debug, Serialize, sqlx::FromRow, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct BorrowerLoan {
    pub id: Uuid,
    pub loan_number: String,
    pub product_name: String,
    pub amount: f64,
    pub interest_rate: f64,
    pub tenor: i32,
    pub status: String,
    pub application_date: DateTime<Utc>,
    pub disbursement_date: Option<DateTime<Utc>>,
    pub total_paid: f64,
    pub outstanding_balance: f64,
}

#[utoipa::path(
    get,
    path = "/api/v1/borrowers/{id}/accounts",
    params(("id" = String, Path, description = "Borrower ID")),
    responses((status = 200, description = "The borrower's savings accounts and loans", body = ApiResponse<serde_json::Value>)),
    tag = "Borrowers"
)]
#[get("/{id}/accounts")]
pub async fn get_borrower_accounts(
    pool: web::Data<PgPool>,
    path: web::Path<String>,
) -> Result<impl Responder, AppError> {
    let id = Uuid::parse_str(&path.into_inner())
        .map_err(|_| AppError::BadRequest("Invalid borrower ID format".to_string()))?;
    let exists: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM borrowers WHERE id = $1)")
        .bind(id)
        .fetch_one(pool.get_ref())
        .await?;
    if !exists {
        return Err(AppError::NotFound("Borrower not found".to_string()));
    }

    let savings = sqlx::query_as::<_, BorrowerSavingsAccount>(
        r#"
        SELECT id, account_number, account_type, balance::float8 AS balance,
               interest_rate::float8 AS interest_rate, status, opened_date, last_transaction_date
        FROM savings_accounts
        WHERE borrower_id = $1
        ORDER BY opened_date DESC
        "#,
    )
    .bind(id)
    .fetch_all(pool.get_ref())
    .await?;

    // Outstanding balance is computed exactly as in the loan list
    let loans = sqlx::query_as::<_, BorrowerLoan>(
        r#"
        SELECT
            l.id, 'LN-' || upper(left(l.id::text, 8)) AS loan_number, lp.name AS product_name,
            l.amount::float8 AS amount, l.interest_rate::float8 AS interest_rate, l.tenor, l.status,
            l.application_date, l.disbursement_date,
            COALESCE((SELECT SUM(amount) FROM payments WHERE loan_id = l.id), 0)::float8 AS total_paid,
            CASE
                WHEN l.status = 'Closed' THEN 0::float8
                WHEN l.status = 'Disbursed' THEN GREATEST(
                    COALESCE((SELECT SUM(total_payment) FROM repayment_schedules WHERE loan_id = l.id), l.amount)
                    - COALESCE((SELECT SUM(amount) FROM payments WHERE loan_id = l.id), 0), 0)::float8
                ELSE l.amount::float8
            END AS outstanding_balance
        FROM loans l
        JOIN loan_products lp ON lp.id = l.product_id
        WHERE l.borrower_id = $1
        ORDER BY l.application_date DESC
        "#,
    )
    .bind(id)
    .fetch_all(pool.get_ref())
    .await?;

    let total_savings: f64 = savings.iter().filter(|a| a.status != "Closed").map(|a| a.balance).sum::<f64>() + 0.0; // + 0.0: an empty sum is -0.0
    let active_loans = loans.iter().filter(|l| l.status == "Disbursed").count();
    // Only disbursed loans are owed; pending/approved amounts are not yet debt
    let total_outstanding: f64 = loans.iter().filter(|l| l.status == "Disbursed").map(|l| l.outstanding_balance).sum::<f64>() + 0.0;

    Ok(HttpResponse::Ok().json(ApiResponse::success(
        serde_json::json!({
            "savings": savings,
            "loans": loans,
            "summary": {
                "savingsAccounts": savings.len(),
                "totalSavings": total_savings,
                "loans": loans.len(),
                "activeLoans": active_loans,
                "totalOutstanding": total_outstanding
            }
        }),
        "Borrower accounts retrieved successfully",
    )))
}

#[utoipa::path(
    delete,
    path = "/api/v1/borrowers/{id}",
    params(("id" = String, Path, description = "Borrower ID")),
    responses(
        (status = 200, description = "Borrower deleted"),
        (status = 409, description = "Borrower has loans, savings or collateral and cannot be deleted")
    ),
    tag = "Borrowers"
)]
#[delete("/{id}")]
pub async fn delete_borrower(
    pool: web::Data<PgPool>,
    path: web::Path<String>,
) -> Result<impl Responder, AppError> {
    let id = Uuid::parse_str(&path.into_inner())
        .map_err(|_| AppError::BadRequest("Invalid borrower ID format".to_string()))?;

    let blockers: (bool, bool, bool) = sqlx::query_as(
        r#"
        SELECT
            EXISTS(SELECT 1 FROM loans WHERE borrower_id = $1),
            EXISTS(SELECT 1 FROM savings_accounts WHERE borrower_id = $1),
            EXISTS(SELECT 1 FROM collateral WHERE borrower_id = $1)
        "#,
    )
    .bind(id)
    .fetch_one(pool.get_ref())
    .await?;

    let mut reasons = Vec::new();
    if blockers.0 { reasons.push("loans"); }
    if blockers.1 { reasons.push("savings accounts"); }
    if blockers.2 { reasons.push("collateral"); }
    if !reasons.is_empty() {
        return Ok(HttpResponse::Conflict().json(ApiResponse::<()>::error(&format!(
            "Borrower cannot be deleted because they have {}. Deactivate the borrower instead.",
            reasons.join(", ")
        ))));
    }

    let result = sqlx::query("DELETE FROM borrowers WHERE id = $1")
        .bind(id)
        .execute(pool.get_ref())
        .await?;
    if result.rows_affected() == 0 {
        return Err(AppError::NotFound("Borrower not found".to_string()));
    }

    Ok(HttpResponse::Ok().json(ApiResponse::<()>::message("Borrower deleted successfully")))
}
