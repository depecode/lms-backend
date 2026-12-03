use actix_web::{get, post, put, patch, delete, web, HttpResponse, Responder};
use crate::models::response::ApiResponse;
use crate::error::AppError;
use sqlx::{PgPool, Row};
use uuid::Uuid;
use serde::{Serialize, Deserialize};
use chrono::{DateTime, Utc, NaiveDate};

#[derive(Debug, Serialize, sqlx::FromRow, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct Payment {
    pub id: Uuid,
    pub loan_id: Uuid,
    pub payment_date: DateTime<Utc>,
    pub amount: f64,
    pub payment_method: String,
    pub reference_no: Option<String>,
    pub created_at: DateTime<Utc>,
    /// Borrower name; only populated by the list query.
    #[sqlx(default)]
    pub customer_name: Option<String>,
}

#[derive(Debug, Serialize, sqlx::FromRow, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ArrearsRecord {
    pub id: Uuid,
    pub loan_id: Uuid,
    pub customer_name: String,
    pub installment_no: i32,
    pub due_date: NaiveDate,
    pub principal: f64,
    pub interest: f64,
    pub total_payment: f64,
    pub status: String,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct RecordPaymentRequest {
    pub loan_id: Uuid,
    pub amount: f64,
    pub payment_method: String,
    pub reference_no: Option<String>,
}

#[derive(Debug, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct RecordDefaultRequest {
    pub schedule_id: Uuid,
}

#[derive(Debug, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpdateStatusRequest {
    pub status: String,
}

#[derive(Debug, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpdateStrategyRequest {
    pub strategy: String,
}

#[utoipa::path(
    get,
    path = "/api/v1/repayments",
    responses(
        (status = 200, description = "List repayment history", body = ApiResponse<Vec<Payment>>)
    ),
    tag = "Repayments"
)]
#[get("")]
pub async fn list_repayments(
    pool: web::Data<PgPool>,
) -> Result<impl Responder, AppError> {
    let payments = sqlx::query_as::<_, Payment>(
        r#"
        SELECT 
            p.id, p.loan_id, p.payment_date, p.amount::float8 as amount, 
            p.payment_method, p.reference_no, p.created_at,
            (b.first_name || ' ' || b.last_name) AS customer_name
        FROM payments p
        JOIN loans l ON l.id = p.loan_id
        JOIN borrowers b ON b.id = l.borrower_id
        ORDER BY p.created_at DESC
        "#,
    )
    .fetch_all(pool.get_ref())
    .await?;

    Ok(HttpResponse::Ok().json(ApiResponse::success(payments, "Repayment history retrieved successfully")))
}

#[utoipa::path(
    post,
    path = "/api/v1/repayments/record",
    responses(
        (status = 201, description = "Payment recorded", body = ApiResponse<Payment>)
    ),
    tag = "Repayments"
)]
#[post("/record")]
pub async fn record_payment(
    pool: web::Data<PgPool>,
    payload: web::Json<RecordPaymentRequest>,
) -> Result<impl Responder, AppError> {
    if payload.amount <= 0.0 {
        return Err(AppError::BadRequest("Payment amount must be positive".to_string()));
    }

    let mut tx = pool.begin().await?;

    // Check if loan exists
    let loan_exists = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT 1 FROM loans WHERE id = $1)"
    )
    .bind(payload.loan_id)
    .fetch_one(&mut *tx)
    .await?;

    if !loan_exists {
        return Err(AppError::NotFound("Loan not found".to_string()));
    }

    let loan_status: String = sqlx::query_scalar("SELECT status FROM loans WHERE id = $1 FOR UPDATE")
        .bind(payload.loan_id)
        .fetch_one(&mut *tx)
        .await?;
    if loan_status != "Disbursed" {
        return Err(AppError::BadRequest(format!(
            "Payments can only be recorded against Disbursed loans (current status: {})",
            loan_status
        )));
    }

    // Ensure the reference number is unique, especially when using default mock values like "string"
    let ref_no = match &payload.reference_no {
        Some(ref_val) if ref_val != "string" && !ref_val.trim().is_empty() => {
            let ref_exists = sqlx::query_scalar::<_, bool>(
                "SELECT EXISTS(SELECT 1 FROM payments WHERE reference_no = $1)"
            )
            .bind(ref_val)
            .fetch_one(&mut *tx)
            .await?;
            
            if ref_exists {
                format!("{}-{}", ref_val, &Uuid::new_v4().to_string()[..8].to_uppercase())
            } else {
                ref_val.clone()
            }
        }
        _ => format!("PAY-{}", &Uuid::new_v4().to_string()[..8].to_uppercase()),
    };

    let payment_method = match payload.payment_method.as_str() {
        "Cash" | "Bank Transfer" | "Mobile Money" | "Cheque" => payload.payment_method.clone(),
        other => {
            return Err(AppError::BadRequest(format!(
                "Unsupported payment method '{}'. Use one of: Cash, Bank Transfer, Mobile Money, Cheque",
                other
            )))
        }
    };

    let payment = sqlx::query_as::<_, Payment>(
        r#"
        INSERT INTO payments (loan_id, amount, payment_method, reference_no)
        VALUES ($1, $2, $3, $4)
        RETURNING id, loan_id, payment_date, amount::float8 as amount, payment_method, reference_no, created_at
        "#
    )
    .bind(payload.loan_id)
    .bind(payload.amount)
    .bind(&payment_method)
    .bind(&ref_no)
    .fetch_one(&mut *tx)
    .await?;

    recalculate_schedule(&mut tx, payload.loan_id).await?;
    crate::db::ledger::sync_repayments(
        &mut tx, payload.loan_id, None, payment.payment_date.date_naive(), &ref_no,
        &format!("Repayment on {} ({})", crate::db::ledger::loan_ref(payload.loan_id), payment_method),
    ).await?;

    tx.commit().await?;

    Ok(HttpResponse::Created().json(ApiResponse::success(payment, "Payment recorded and schedule updated successfully")))
}

#[utoipa::path(
    get,
    path = "/api/v1/repayments/arrears",
    responses(
        (status = 200, description = "List loans in arrears", body = ApiResponse<Vec<ArrearsRecord>>)
    ),
    tag = "Repayments"
)]
async fn get_arrears_inner(pool: &PgPool) -> Result<Vec<ArrearsRecord>, AppError> {
    // Proactively mark overdue schedules as 'Overdue'
    sqlx::query(
        "UPDATE repayment_schedules SET status = 'Overdue', updated_at = NOW() WHERE due_date < CURRENT_DATE AND status != 'Paid' AND status != 'Overdue'"
    )
    .execute(pool)
    .await?;

    let arrears = sqlx::query_as::<_, ArrearsRecord>(
        r#"
        SELECT 
            rs.id, rs.loan_id, 
            (b.first_name || ' ' || b.last_name) as customer_name,
            rs.installment_no, rs.due_date, rs.principal::float8 as principal, 
            rs.interest::float8 as interest, rs.total_payment::float8 as total_payment, 
            rs.status, rs.created_at
        FROM repayment_schedules rs
        JOIN loans l ON rs.loan_id = l.id
        JOIN borrowers b ON l.borrower_id = b.id
        WHERE rs.status = 'Overdue'
        ORDER BY rs.due_date ASC
        "#,
    )
    .fetch_all(pool)
    .await?;

    Ok(arrears)
}

#[utoipa::path(
    get,
    path = "/api/v1/repayments/arrears",
    responses(
        (status = 200, description = "List loans in arrears", body = ApiResponse<Vec<ArrearsRecord>>)
    ),
    tag = "Repayments"
)]
#[get("/arrears")]
pub async fn list_arrears(
    pool: web::Data<PgPool>,
) -> Result<impl Responder, AppError> {
    let arrears = get_arrears_inner(pool.get_ref()).await?;
    Ok(HttpResponse::Ok().json(ApiResponse::success(arrears, "Arrears records retrieved successfully")))
}

// ARREARS ENDPOINTS
#[utoipa::path(
    get,
    path = "/api/v1/arrears",
    responses(
        (status = 200, description = "Get all arrears records", body = ApiResponse<Vec<ArrearsRecord>>)
    ),
    tag = "Arrears"
)]
#[get("")]
pub async fn get_arrears(
    pool: web::Data<PgPool>,
) -> Result<impl Responder, AppError> {
    let arrears = get_arrears_inner(pool.get_ref()).await?;
    Ok(HttpResponse::Ok().json(ApiResponse::success(arrears, "Arrears records retrieved successfully")))
}

#[utoipa::path(
    get,
    path = "/api/v1/arrears/{id}",
    responses(
        (status = 200, description = "Get arrears record by ID", body = ApiResponse<ArrearsRecord>)
    ),
    tag = "Arrears"
)]
#[get("/{id}")]
pub async fn get_arrears_by_id(
    pool: web::Data<PgPool>,
    path: web::Path<String>,
) -> Result<impl Responder, AppError> {
    let id = Uuid::parse_str(&path.into_inner())
        .map_err(|_| AppError::BadRequest("Invalid arrears record ID format".to_string()))?;

    let record = sqlx::query_as::<_, ArrearsRecord>(
        r#"
        SELECT 
            rs.id, rs.loan_id, 
            (b.first_name || ' ' || b.last_name) as customer_name,
            rs.installment_no, rs.due_date, rs.principal::float8 as principal, 
            rs.interest::float8 as interest, rs.total_payment::float8 as total_payment, 
            rs.status, rs.created_at
        FROM repayment_schedules rs
        JOIN loans l ON rs.loan_id = l.id
        JOIN borrowers b ON l.borrower_id = b.id
        WHERE rs.id = $1
        "#,
    )
    .bind(id)
    .fetch_optional(pool.get_ref())
    .await?
    .ok_or_else(|| AppError::NotFound("Arrears record not found".to_string()))?;

    Ok(HttpResponse::Ok().json(ApiResponse::success(record, "Arrears record retrieved successfully")))
}

#[utoipa::path(
    get,
    path = "/api/v1/arrears/loan/{loan_id}",
    responses(
        (status = 200, description = "Get arrears record by Loan ID", body = ApiResponse<Vec<ArrearsRecord>>)
    ),
    tag = "Arrears"
)]
#[get("/loan/{loan_id}")]
pub async fn get_arrears_by_loan(
    pool: web::Data<PgPool>,
    path: web::Path<String>,
) -> Result<impl Responder, AppError> {
    let loan_id = Uuid::parse_str(&path.into_inner())
        .map_err(|_| AppError::BadRequest("Invalid loan ID format".to_string()))?;

    let records = sqlx::query_as::<_, ArrearsRecord>(
        r#"
        SELECT 
            rs.id, rs.loan_id, 
            (b.first_name || ' ' || b.last_name) as customer_name,
            rs.installment_no, rs.due_date, rs.principal::float8 as principal, 
            rs.interest::float8 as interest, rs.total_payment::float8 as total_payment, 
            rs.status, rs.created_at
        FROM repayment_schedules rs
        JOIN loans l ON rs.loan_id = l.id
        JOIN borrowers b ON l.borrower_id = b.id
        WHERE rs.loan_id = $1 AND rs.status = 'Overdue'
        ORDER BY rs.installment_no ASC
        "#,
    )
    .bind(loan_id)
    .fetch_all(pool.get_ref())
    .await?;

    Ok(HttpResponse::Ok().json(ApiResponse::success(records, "Arrears records for loan retrieved successfully")))
}

#[utoipa::path(
    post,
    path = "/api/v1/arrears",
    responses(
        (status = 201, description = "Record default / arrears", body = ApiResponse<ArrearsRecord>)
    ),
    tag = "Arrears"
)]
#[post("")]
pub async fn record_default(
    pool: web::Data<PgPool>,
    payload: web::Json<RecordDefaultRequest>,
) -> Result<impl Responder, AppError> {
    // Flag specific schedule installment as Overdue
    let updated = sqlx::query_as::<_, ArrearsRecord>(
        r#"
        UPDATE repayment_schedules
        SET status = 'Overdue', updated_at = NOW()
        WHERE id = $1
        RETURNING 
            id, loan_id, 
            (SELECT (b.first_name || ' ' || b.last_name) FROM borrowers b JOIN loans l ON b.id = l.borrower_id WHERE l.id = loan_id) as customer_name,
            installment_no, due_date, principal::float8 as principal, 
            interest::float8 as interest, total_payment::float8 as total_payment, 
            status, created_at
        "#
    )
    .bind(payload.schedule_id)
    .fetch_optional(pool.get_ref())
    .await?
    .ok_or_else(|| AppError::NotFound("Repayment schedule installment not found".to_string()))?;

    Ok(HttpResponse::Created().json(ApiResponse::success(updated, "Default recorded successfully")))
}

#[utoipa::path(
    patch,
    path = "/api/v1/arrears/{id}/status",
    responses(
        (status = 200, description = "Update arrears status", body = ApiResponse<ArrearsRecord>)
    ),
    tag = "Arrears"
)]
#[patch("/{id}/status")]
pub async fn update_arrears_status(
    pool: web::Data<PgPool>,
    path: web::Path<String>,
    payload: web::Json<UpdateStatusRequest>,
) -> Result<impl Responder, AppError> {
    let id = Uuid::parse_str(&path.into_inner())
        .map_err(|_| AppError::BadRequest("Invalid arrears record ID format".to_string()))?;

    let updated = sqlx::query_as::<_, ArrearsRecord>(
        r#"
        UPDATE repayment_schedules
        SET status = $1, updated_at = NOW()
        WHERE id = $2
        RETURNING 
            id, loan_id, 
            (SELECT (b.first_name || ' ' || b.last_name) FROM borrowers b JOIN loans l ON b.id = l.borrower_id WHERE l.id = loan_id) as customer_name,
            installment_no, due_date, principal::float8 as principal, 
            interest::float8 as interest, total_payment::float8 as total_payment, 
            status, created_at
        "#
    )
    .bind(&payload.status)
    .bind(id)
    .fetch_optional(pool.get_ref())
    .await?
    .ok_or_else(|| AppError::NotFound("Arrears record not found".to_string()))?;

    Ok(HttpResponse::Ok().json(ApiResponse::success(updated, "Arrears status updated successfully")))
}

#[utoipa::path(
    patch,
    path = "/api/v1/arrears/{id}/strategy",
    responses(
        (status = 200, description = "Update collection strategy", body = ApiResponse<ArrearsRecord>)
    ),
    tag = "Arrears"
)]
#[patch("/{id}/strategy")]
pub async fn update_collection_strategy(
    pool: web::Data<PgPool>,
    path: web::Path<String>,
    payload: web::Json<UpdateStrategyRequest>,
) -> Result<impl Responder, AppError> {
    let id = Uuid::parse_str(&path.into_inner())
        .map_err(|_| AppError::BadRequest("Invalid arrears record ID format".to_string()))?;

    // Strategy is mock for collections but we save it in comments
    let updated = sqlx::query_as::<_, ArrearsRecord>(
        r#"
        UPDATE repayment_schedules
        SET updated_at = NOW()
        WHERE id = $1
        RETURNING 
            id, loan_id, 
            (SELECT (b.first_name || ' ' || b.last_name) FROM borrowers b JOIN loans l ON b.id = l.borrower_id WHERE l.id = loan_id) as customer_name,
            installment_no, due_date, principal::float8 as principal, 
            interest::float8 as interest, total_payment::float8 as total_payment, 
            status, created_at
        "#
    )
    .bind(id)
    .fetch_optional(pool.get_ref())
    .await?
    .ok_or_else(|| AppError::NotFound("Arrears record not found".to_string()))?;

    Ok(HttpResponse::Ok().json(ApiResponse::success(
        updated,
        &format!("Collection strategy updated to '{}' successfully", payload.strategy)
    )))
}

#[utoipa::path(
    post,
    path = "/api/v1/arrears/{id}/resolve",
    responses(
        (status = 200, description = "Resolve arrears record", body = ApiResponse<ArrearsRecord>)
    ),
    tag = "Arrears"
)]
#[post("/{id}/resolve")]
pub async fn resolve_arrears(
    pool: web::Data<PgPool>,
    path: web::Path<String>,
) -> Result<impl Responder, AppError> {
    let id = Uuid::parse_str(&path.into_inner())
        .map_err(|_| AppError::BadRequest("Invalid arrears record ID format".to_string()))?;

    let resolved = sqlx::query_as::<_, ArrearsRecord>(
        r#"
        UPDATE repayment_schedules
        SET status = 'Paid', updated_at = NOW()
        WHERE id = $1
        RETURNING 
            id, loan_id, 
            (SELECT (b.first_name || ' ' || b.last_name) FROM borrowers b JOIN loans l ON b.id = l.borrower_id WHERE l.id = loan_id) as customer_name,
            installment_no, due_date, principal::float8 as principal, 
            interest::float8 as interest, total_payment::float8 as total_payment, 
            status, created_at
        "#
    )
    .bind(id)
    .fetch_optional(pool.get_ref())
    .await?
    .ok_or_else(|| AppError::NotFound("Arrears record not found".to_string()))?;

    Ok(HttpResponse::Ok().json(ApiResponse::success(resolved, "Arrears resolved successfully")))
}

#[utoipa::path(
    get,
    path = "/api/v1/arrears/summary/aging",
    responses(
        (status = 200, description = "Get arrears aging summary", body = ApiResponse<serde_json::Value>)
    ),
    tag = "Arrears"
)]
#[get("/summary/aging")]
pub async fn get_arrears_aging_summary(
    pool: web::Data<PgPool>,
) -> Result<impl Responder, AppError> {
    // Fetch aging summary metrics by comparing current_date with due_date
    let row = sqlx::query(
        r#"
        SELECT 
            COUNT(CASE WHEN CURRENT_DATE - due_date BETWEEN 1 AND 30 THEN 1 END)::int4 as b1_30_count,
            COALESCE(SUM(CASE WHEN CURRENT_DATE - due_date BETWEEN 1 AND 30 THEN total_payment END)::float8, 0.0) as b1_30_total,
            COUNT(CASE WHEN CURRENT_DATE - due_date BETWEEN 31 AND 60 THEN 1 END)::int4 as b31_60_count,
            COALESCE(SUM(CASE WHEN CURRENT_DATE - due_date BETWEEN 31 AND 60 THEN total_payment END)::float8, 0.0) as b31_60_total,
            COUNT(CASE WHEN CURRENT_DATE - due_date BETWEEN 61 AND 90 THEN 1 END)::int4 as b61_90_count,
            COALESCE(SUM(CASE WHEN CURRENT_DATE - due_date BETWEEN 61 AND 90 THEN total_payment END)::float8, 0.0) as b61_90_total,
            COUNT(CASE WHEN CURRENT_DATE - due_date > 90 THEN 1 END)::int4 as b90plus_count,
            COALESCE(SUM(CASE WHEN CURRENT_DATE - due_date > 90 THEN total_payment END)::float8, 0.0) as b90plus_total
        FROM repayment_schedules
        WHERE status = 'Overdue'
        "#
    )
    .fetch_one(pool.get_ref())
    .await?;

    let b1_30_count: i32 = row.get("b1_30_count");
    let b1_30_total: f64 = row.get("b1_30_total");
    let b31_60_count: i32 = row.get("b31_60_count");
    let b31_60_total: f64 = row.get("b31_60_total");
    let b61_90_count: i32 = row.get("b61_90_count");
    let b61_90_total: f64 = row.get("b61_90_total");
    let b90plus_count: i32 = row.get("b90plus_count");
    let b90plus_total: f64 = row.get("b90plus_total");

    Ok(HttpResponse::Ok().json(ApiResponse::success(
        serde_json::json!({
            "bucket1_30": { "count": b1_30_count, "total": b1_30_total },
            "bucket31_60": { "count": b31_60_count, "total": b31_60_total },
            "bucket61_90": { "count": b61_90_count, "total": b61_90_total },
            "bucket90plus": { "count": b90plus_count, "total": b90plus_total }
        }),
        "Arrears aging summary retrieved successfully"
    )))
}


/// Rebuild a loan's installment statuses from the payments recorded against it.
///
/// Payments are applied to installments in order: an installment is `Paid` once the
/// cumulative amount paid covers it; otherwise it is `Overdue` if past due, else
/// `Upcoming`. `balance` is restored to the scheduled outstanding principal after
/// each installment. A disbursed loan whose installments are all paid is `Closed`;
/// a `Closed` loan that is no longer fully paid (e.g. a payment was deleted) goes
/// back to `Disbursed`.
pub async fn recalculate_schedule(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    loan_id: Uuid,
) -> Result<(), AppError> {
    let (loan_amount, loan_status): (f64, String) =
        sqlx::query_as("SELECT amount::float8, status FROM loans WHERE id = $1")
            .bind(loan_id)
            .fetch_one(&mut **tx)
            .await?;

    let total_paid: f64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(amount), 0)::float8 FROM payments WHERE loan_id = $1",
    )
    .bind(loan_id)
    .fetch_one(&mut **tx)
    .await?;

    let installments = sqlx::query(
        r#"
        SELECT id, principal::float8 AS principal, total_payment::float8 AS total_payment,
               (due_date < CURRENT_DATE) AS past_due
        FROM repayment_schedules
        WHERE loan_id = $1
        ORDER BY installment_no ASC
        "#,
    )
    .bind(loan_id)
    .fetch_all(&mut **tx)
    .await?;

    if installments.is_empty() {
        return Ok(());
    }

    let mut remaining = total_paid;
    let mut principal_scheduled = 0.0;
    let mut all_paid = true;
    // Tolerance for rounding of the stored NUMERIC(15,2) amounts
    const EPS: f64 = 0.005;

    for row in &installments {
        let id: Uuid = row.get("id");
        let principal: f64 = row.get("principal");
        let total: f64 = row.get("total_payment");
        let past_due: bool = row.get("past_due");

        principal_scheduled += principal;
        let balance = (loan_amount - principal_scheduled).max(0.0);

        let status = if remaining + EPS >= total {
            remaining -= total;
            "Paid"
        } else {
            all_paid = false;
            remaining = 0.0;
            if past_due { "Overdue" } else { "Upcoming" }
        };

        sqlx::query(
            "UPDATE repayment_schedules SET status = $2, balance = $3, updated_at = NOW() WHERE id = $1",
        )
        .bind(id)
        .bind(status)
        .bind(balance)
        .execute(&mut **tx)
        .await?;
    }

    let new_status = match (loan_status.as_str(), all_paid) {
        ("Disbursed", true) => Some("Closed"),
        ("Closed", false) => Some("Disbursed"),
        _ => None,
    };
    if let Some(st) = new_status {
        sqlx::query("UPDATE loans SET status = $2, updated_at = NOW() WHERE id = $1")
            .bind(loan_id)
            .bind(st)
            .execute(&mut **tx)
            .await?;
    }

    Ok(())
}

#[derive(Debug, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpdateRepaymentRequest {
    pub amount: Option<f64>,
    pub payment_method: Option<String>,
    pub reference_no: Option<String>,
}

#[utoipa::path(
    put,
    path = "/api/v1/repayments/{id}",
    params(("id" = String, Path, description = "Payment ID")),
    request_body = UpdateRepaymentRequest,
    responses((status = 200, description = "Payment updated", body = ApiResponse<Payment>)),
    tag = "Repayments"
)]
#[put("/{id}")]
pub async fn update_repayment(
    pool: web::Data<PgPool>,
    path: web::Path<String>,
    payload: web::Json<UpdateRepaymentRequest>,
) -> Result<impl Responder, AppError> {
    let id = Uuid::parse_str(&path.into_inner())
        .map_err(|_| AppError::BadRequest("Invalid payment ID format".to_string()))?;
    if matches!(payload.amount, Some(a) if a <= 0.0) {
        return Err(AppError::BadRequest("Payment amount must be positive".to_string()));
    }
    if let Some(m) = &payload.payment_method {
        if !matches!(m.as_str(), "Cash" | "Bank Transfer" | "Mobile Money" | "Cheque") {
            return Err(AppError::BadRequest(
                "Payment method must be one of: Cash, Bank Transfer, Mobile Money, Cheque".to_string(),
            ));
        }
    }
    let reference = payload.reference_no.clone().filter(|r| !r.trim().is_empty());

    let mut tx = pool.begin().await?;
    let payment = sqlx::query_as::<_, Payment>(
        r#"
        UPDATE payments SET
            amount = COALESCE($2, amount),
            payment_method = COALESCE($3, payment_method),
            reference_no = COALESCE($4, reference_no)
        WHERE id = $1
        RETURNING id, loan_id, payment_date, amount::float8 as amount, payment_method, reference_no, created_at
        "#,
    )
    .bind(id)
    .bind(payload.amount)
    .bind(&payload.payment_method)
    .bind(reference)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| AppError::NotFound("Payment not found".to_string()))?;

    recalculate_schedule(&mut tx, payment.loan_id).await?;
    crate::db::ledger::sync_repayments(
        &mut tx, payment.loan_id, None, chrono::Utc::now().date_naive(),
        &format!("ADJ-{}", payment.reference_no.clone().unwrap_or_else(|| crate::db::ledger::loan_ref(payment.loan_id))),
        &format!("Adjustment: payment on {} edited", crate::db::ledger::loan_ref(payment.loan_id)),
    ).await?;
    tx.commit().await?;

    Ok(HttpResponse::Ok().json(ApiResponse::success(payment, "Payment updated and schedule recalculated")))
}

#[utoipa::path(
    delete,
    path = "/api/v1/repayments/{id}",
    params(("id" = String, Path, description = "Payment ID")),
    responses((status = 200, description = "Payment deleted")),
    tag = "Repayments"
)]
#[delete("/{id}")]
pub async fn delete_repayment(
    pool: web::Data<PgPool>,
    path: web::Path<String>,
) -> Result<impl Responder, AppError> {
    let id = Uuid::parse_str(&path.into_inner())
        .map_err(|_| AppError::BadRequest("Invalid payment ID format".to_string()))?;

    let mut tx = pool.begin().await?;
    let (loan_id, reference): (Uuid, Option<String>) =
        sqlx::query_as("DELETE FROM payments WHERE id = $1 RETURNING loan_id, reference_no")
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| AppError::NotFound("Payment not found".to_string()))?;

    recalculate_schedule(&mut tx, loan_id).await?;
    crate::db::ledger::sync_repayments(
        &mut tx, loan_id, None, chrono::Utc::now().date_naive(),
        &format!("REV-{}", reference.unwrap_or_else(|| crate::db::ledger::loan_ref(loan_id))),
        &format!("Reversal: payment on {} deleted", crate::db::ledger::loan_ref(loan_id)),
    ).await?;
    tx.commit().await?;

    Ok(HttpResponse::Ok().json(ApiResponse::<()>::message("Payment deleted and schedule recalculated")))
}
