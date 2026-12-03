use actix_web::{get, post, put, web, HttpResponse, Responder};
use crate::models::response::ApiResponse;
use crate::error::AppError;
use sqlx::{PgPool, Row};
use uuid::Uuid;
use serde::{Serialize, Deserialize};
use chrono::{DateTime, Utc, Duration};

#[derive(Debug, Serialize, sqlx::FromRow, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct Loan {
    pub id: Uuid,
    pub customer_id: Uuid,
    pub customer_name: String,
    pub customer_email: String,
    pub customer_phone: String,
    pub amount: f64,
    pub tenor: i32,
    pub interest_rate: f64,
    pub status: String,
    pub r#type: String,
    pub product_id: Uuid,
    pub product_name: String,
    pub application_date: DateTime<Utc>,
    pub approval_date: Option<DateTime<Utc>>,
    pub disbursement_date: Option<DateTime<Utc>>,
    pub purpose: Option<String>,
    pub borrower_income: Option<f64>,
    pub outstanding_balance: f64,
}

#[derive(Debug, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SubmitLoanRequest {
    pub borrower_id: Uuid,
    pub product_id: Uuid,
    pub amount: f64,
    pub tenor: i32,
    pub interest_rate: f64,
    pub purpose: Option<String>,
}


const LOAN_SELECT: &str = r#"
        SELECT 
            l.id, l.borrower_id as customer_id, 
            (b.first_name || ' ' || b.last_name) as customer_name,
            b.email as customer_email, b.phone as customer_phone,
            l.amount::float8 as amount, l.tenor, l.interest_rate::float8 as interest_rate, 
            l.status, lp.type as type, l.product_id, lp.name as product_name, l.application_date, l.approval_date, 
            l.disbursement_date, l.purpose,
            b.monthly_income::float8 AS borrower_income,
            CASE
                WHEN l.status = 'Closed' THEN 0::float8
                WHEN l.status = 'Disbursed' THEN GREATEST(
                    COALESCE((SELECT SUM(total_payment) FROM repayment_schedules WHERE loan_id = l.id), l.amount)
                    - COALESCE((SELECT SUM(amount) FROM payments WHERE loan_id = l.id), 0), 0)::float8
                ELSE l.amount::float8
            END AS outstanding_balance
        FROM loans l
        JOIN borrowers b ON l.borrower_id = b.id
        JOIN loan_products lp ON l.product_id = lp.id
"#;

/// Fetch a single loan by id, returning 404 if it does not exist.
async fn fetch_loan(pool: &PgPool, id: Uuid) -> Result<Loan, AppError> {
    sqlx::query_as::<_, Loan>(&format!("{} WHERE l.id = $1", LOAN_SELECT))
        .bind(id)
        .fetch_optional(pool)
        .await?
        .ok_or_else(|| AppError::NotFound("Loan not found".to_string()))
}

fn parse_loan_id(raw: String) -> Result<Uuid, AppError> {
    Uuid::parse_str(&raw).map_err(|_| AppError::BadRequest("Invalid loan ID format".to_string()))
}

/// Accepts a JSON number or a numeric string (Angular form controls often hold strings).
fn de_opt_num<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<f64>, D::Error> {
    use serde::de::Error;
    match Option::<serde_json::Value>::deserialize(d)? {
        None | Some(serde_json::Value::Null) => Ok(None),
        Some(serde_json::Value::Number(n)) => Ok(n.as_f64()),
        Some(serde_json::Value::String(s)) if s.trim().is_empty() => Ok(None),
        Some(serde_json::Value::String(s)) => s.trim().parse::<f64>().map(Some).map_err(D::Error::custom),
        Some(other) => Err(D::Error::custom(format!("expected a number, got {}", other))),
    }
}

#[derive(Debug, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpdateLoanRequest {
    #[serde(default, deserialize_with = "de_opt_num")]
    pub amount: Option<f64>,
    #[serde(default, deserialize_with = "de_opt_num")]
    pub tenor: Option<f64>,
    #[serde(default, deserialize_with = "de_opt_num")]
    pub interest_rate: Option<f64>,
    pub purpose: Option<String>,
}

#[derive(Debug, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct RejectLoanRequest {
    pub reason: Option<String>,
}

#[derive(Debug, Serialize, sqlx::FromRow, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ScheduleInstallment {
    pub id: Uuid,
    pub loan_id: Uuid,
    pub installment_no: i32,
    pub due_date: chrono::NaiveDate,
    pub principal: f64,
    pub interest: f64,
    pub total_payment: f64,
    pub balance: f64,
    pub status: String,
}

#[derive(Debug, Deserialize)]
pub struct ExportLoansQuery {
    pub status: Option<String>,
    #[serde(rename = "type")]
    pub loan_type: Option<String>,
}

#[utoipa::path(
    get,
    path = "/api/v1/loans",
    responses(
        (status = 200, description = "List loans", body = ApiResponse<Vec<Loan>>)
    ),
    tag = "Loans"
)]
#[get("")]
pub async fn list_loans(
    pool: web::Data<PgPool>,
) -> Result<impl Responder, AppError> {
    let loans = sqlx::query_as::<_, Loan>(
        r#"
        SELECT 
            l.id, l.borrower_id as customer_id, 
            (b.first_name || ' ' || b.last_name) as customer_name,
            b.email as customer_email, b.phone as customer_phone,
            l.amount::float8 as amount, l.tenor, l.interest_rate::float8 as interest_rate, 
            l.status, lp.type as type, l.product_id, lp.name as product_name, l.application_date, l.approval_date, 
            l.disbursement_date, l.purpose,
            b.monthly_income::float8 AS borrower_income,
            CASE
                WHEN l.status = 'Closed' THEN 0::float8
                WHEN l.status = 'Disbursed' THEN GREATEST(
                    COALESCE((SELECT SUM(total_payment) FROM repayment_schedules WHERE loan_id = l.id), l.amount)
                    - COALESCE((SELECT SUM(amount) FROM payments WHERE loan_id = l.id), 0), 0)::float8
                ELSE l.amount::float8
            END AS outstanding_balance
        FROM loans l
        JOIN borrowers b ON l.borrower_id = b.id
        JOIN loan_products lp ON l.product_id = lp.id
        ORDER BY l.created_at DESC
        "#,
    )
    .fetch_all(pool.get_ref())
    .await?;

    Ok(HttpResponse::Ok().json(ApiResponse::success(loans, "Loans retrieved successfully")))
}

#[utoipa::path(
    post,
    path = "/api/v1/loans",
    responses(
        (status = 201, description = "Loan application created successfully", body = ApiResponse<Loan>)
    ),
    tag = "Loans"
)]
#[post("")]
pub async fn submit_loan(
    pool: web::Data<PgPool>,
    payload: web::Json<SubmitLoanRequest>,
) -> Result<impl Responder, AppError> {
    // Verify borrower exists
    let borrower_exists = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT 1 FROM borrowers WHERE id = $1)"
    )
    .bind(payload.borrower_id)
    .fetch_one(pool.get_ref())
    .await?;

    if !borrower_exists {
        return Err(AppError::NotFound("Borrower not found".to_string()));
    }

    // Verify product exists
    let product_exists = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT 1 FROM loan_products WHERE id = $1)"
    )
    .bind(payload.product_id)
    .fetch_one(pool.get_ref())
    .await?;

    if !product_exists {
        return Err(AppError::NotFound("Loan product not found".to_string()));
    }
    validate_against_product(pool.get_ref(), payload.product_id, payload.amount, payload.tenor as f64, payload.interest_rate).await?;

    let loan_id = sqlx::query_scalar::<_, Uuid>(
        r#"
        INSERT INTO loans (
            borrower_id, product_id, amount, tenor, interest_rate, status, purpose
        ) VALUES (
            $1, $2, $3, $4, $5, 'Pending', $6
        ) RETURNING id
        "#
    )
    .bind(payload.borrower_id)
    .bind(payload.product_id)
    .bind(payload.amount)
    .bind(payload.tenor)
    .bind(payload.interest_rate)
    .bind(&payload.purpose)
    .fetch_one(pool.get_ref())
    .await?;

    let loan = fetch_loan(pool.get_ref(), loan_id).await?;

    Ok(HttpResponse::Created().json(ApiResponse::success(loan, "Loan application created successfully")))
}

#[utoipa::path(
    get,
    path = "/api/v1/loans/{id}",
    params(
        ("id" = String, Path, description = "Loan ID")
    ),
    responses(
        (status = 200, description = "Loan details retrieved successfully", body = ApiResponse<Loan>)
    ),
    tag = "Loans"
)]
#[get("/{id}")]
pub async fn get_loan(
    pool: web::Data<PgPool>,
    path: web::Path<String>,
) -> Result<impl Responder, AppError> {
    let id = Uuid::parse_str(&path.into_inner())
        .map_err(|_| AppError::BadRequest("Invalid loan ID format".to_string()))?;

    let loan = fetch_loan(pool.get_ref(), id).await?;

    Ok(HttpResponse::Ok().json(ApiResponse::success(loan, "Loan details retrieved successfully")))
}

#[utoipa::path(
    post,
    path = "/api/v1/loans/{id}/approve",
    params(
        ("id" = String, Path, description = "Loan ID")
    ),
    responses(
        (status = 200, description = "Loan approved successfully", body = ApiResponse<Loan>)
    ),
    tag = "Loans"
)]
#[post("/{id}/approve")]
pub async fn approve_loan(
    pool: web::Data<PgPool>,
    path: web::Path<String>,
) -> Result<impl Responder, AppError> {
    let id = Uuid::parse_str(&path.into_inner())
        .map_err(|_| AppError::BadRequest("Invalid loan ID format".to_string()))?;

    let current = fetch_loan(pool.get_ref(), id).await?;
    if current.status != "Pending" {
        return Err(AppError::BadRequest(format!("Only Pending loans can be approved (current status: {})", current.status)));
    }

    sqlx::query(
        "UPDATE loans SET status = 'Approved', approval_date = NOW(), updated_at = NOW() WHERE id = $1"
    )
    .bind(id)
    .execute(pool.get_ref())
    .await?;

    let loan = fetch_loan(pool.get_ref(), id).await?;

    Ok(HttpResponse::Ok().json(ApiResponse::success(loan, "Loan approved successfully")))
}

#[utoipa::path(
    post,
    path = "/api/v1/loans/{id}/disburse",
    params(
        ("id" = String, Path, description = "Loan ID")
    ),
    responses(
        (status = 200, description = "Loan disbursed successfully", body = ApiResponse<Loan>)
    ),
    tag = "Loans"
)]
#[post("/{id}/disburse")]
pub async fn disburse_loan(
    pool: web::Data<PgPool>,
    path: web::Path<String>,
) -> Result<impl Responder, AppError> {
    let id = Uuid::parse_str(&path.into_inner())
        .map_err(|_| AppError::BadRequest("Invalid loan ID format".to_string()))?;

    let mut tx = pool.begin().await?;

    // Check existing
    let existing_loan = sqlx::query_as::<_, Loan>(
        r#"
        SELECT 
            l.id, l.borrower_id as customer_id, 
            (b.first_name || ' ' || b.last_name) as customer_name,
            b.email as customer_email, b.phone as customer_phone,
            l.amount::float8 as amount, l.tenor, l.interest_rate::float8 as interest_rate, 
            l.status, lp.type as type, l.product_id, lp.name as product_name, l.application_date, l.approval_date, 
            l.disbursement_date, l.purpose,
            b.monthly_income::float8 AS borrower_income,
            CASE
                WHEN l.status = 'Closed' THEN 0::float8
                WHEN l.status = 'Disbursed' THEN GREATEST(
                    COALESCE((SELECT SUM(total_payment) FROM repayment_schedules WHERE loan_id = l.id), l.amount)
                    - COALESCE((SELECT SUM(amount) FROM payments WHERE loan_id = l.id), 0), 0)::float8
                ELSE l.amount::float8
            END AS outstanding_balance
        FROM loans l
        JOIN borrowers b ON l.borrower_id = b.id
        JOIN loan_products lp ON l.product_id = lp.id
        WHERE l.id = $1 FOR UPDATE
        "#,
    )
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| AppError::NotFound("Loan not found".to_string()))?;

    if existing_loan.status != "Approved" && existing_loan.status != "Pending" {
        return Err(AppError::BadRequest("Loan must be in Approved or Pending status to disburse".to_string()));
    }

    // Update status
    sqlx::query(
        "UPDATE loans SET status = 'Disbursed', disbursement_date = NOW(), updated_at = NOW() WHERE id = $1"
    )
    .bind(id)
    .execute(&mut *tx)
    .await?;

    // Generate Repayment Schedule Installments (Equal Monthly Installments)
    let p = existing_loan.amount;
    let t = existing_loan.tenor;
    let r_annual = existing_loan.interest_rate;
    let r_monthly = r_annual / 12.0 / 100.0;

    let emi = if r_monthly > 0.0 {
        p * (r_monthly * (1.0 + r_monthly).powi(t)) / ((1.0 + r_monthly).powi(t) - 1.0)
    } else {
        p / (t as f64)
    };

    let start_date = Utc::now().naive_utc().date();
    let mut balance = p;

    for i in 1..=t {
        let installment_due_date = start_date + Duration::days(30 * i as i64);
        let interest = if r_monthly > 0.0 { balance * r_monthly } else { 0.0 };
        let principal = emi - interest;
        balance -= principal;
        
        let final_balance = if i == t { 0.0 } else { balance.max(0.0) };

        sqlx::query(
            r#"
            INSERT INTO repayment_schedules (loan_id, installment_no, due_date, principal, interest, total_payment, balance, status)
            VALUES ($1, $2, $3, $4, $5, $6, $7, 'Upcoming')
            "#
        )
        .bind(id)
        .bind(i)
        .bind(installment_due_date)
        .bind(principal)
        .bind(interest)
        .bind(emi)
        .bind(final_balance)
        .execute(&mut *tx)
        .await?;
    }

    // Dr Loans Receivable / Cr Cash
    crate::db::ledger::post_disbursement(
        &mut tx, id, p, start_date,
        &existing_loan.customer_name,
    ).await?;

    tx.commit().await?;

    // Refetch updated loan info
    let loan = fetch_loan(pool.get_ref(), id).await?;

    Ok(HttpResponse::Ok().json(ApiResponse::success(loan, "Loan disbursed and repayment schedule generated successfully")))
}

#[utoipa::path(
    get,
    path = "/api/v1/loans/scoring/{id}",
    params(
        ("id" = String, Path, description = "Loan ID")
    ),
    responses(
        (status = 200, description = "Credit score analysis retrieved successfully", body = ApiResponse<serde_json::Value>)
    ),
    tag = "Loans"
)]
#[get("/scoring/{id}")]
pub async fn get_loan_scoring(
    pool: web::Data<PgPool>,
    path: web::Path<String>,
) -> Result<impl Responder, AppError> {
    let id = Uuid::parse_str(&path.into_inner())
        .map_err(|_| AppError::BadRequest("Invalid loan ID format".to_string()))?;

    let analysis = compute_credit_score(pool.get_ref(), id).await?;
    Ok(HttpResponse::Ok().json(ApiResponse::success(analysis, "Credit score analysis retrieved successfully")))
}

/// Monthly installment for an amortised loan.
fn emi(amount: f64, annual_rate: f64, months: i32) -> f64 {
    let n = months.max(1) as f64;
    let r = annual_rate / 12.0 / 100.0;
    if r <= 0.0 { amount / n } else { amount * r * (1.0 + r).powf(n) / ((1.0 + r).powf(n) - 1.0) }
}

/// Transparent points-based score (300-850) built only from data in the system.
/// Every factor is returned with its points so a reviewer can see why.
pub async fn compute_credit_score(pool: &PgPool, loan_id: Uuid) -> Result<serde_json::Value, AppError> {
    let loan = sqlx::query(
        r#"
        SELECT l.borrower_id, l.amount::float8 AS amount, l.tenor, l.interest_rate::float8 AS rate,
               b.kyc_status, b.monthly_income::float8 AS income, lp.min_credit_score
        FROM loans l JOIN borrowers b ON b.id = l.borrower_id JOIN loan_products lp ON lp.id = l.product_id
        WHERE l.id = $1
        "#,
    )
    .bind(loan_id)
    .fetch_optional(pool)
    .await?
    .ok_or_else(|| AppError::NotFound("Loan not found".to_string()))?;

    let borrower_id: Uuid = loan.get("borrower_id");
    let amount: f64 = loan.get("amount");
    let this_emi = emi(amount, loan.get("rate"), loan.get("tenor"));
    let kyc: String = loan.get("kyc_status");
    let income: Option<f64> = loan.get("income");
    let min_score: i32 = loan.get("min_credit_score");

    let hist = sqlx::query(
        r#"
        SELECT
          (SELECT COUNT(*) FROM repayment_schedules rs JOIN loans l ON l.id = rs.loan_id
             WHERE l.borrower_id = $1 AND l.id <> $2 AND rs.status <> 'Paid' AND rs.due_date < CURRENT_DATE) AS overdue,
          (SELECT COUNT(*) FROM repayment_schedules rs JOIN loans l ON l.id = rs.loan_id
             WHERE l.borrower_id = $1 AND l.id <> $2 AND rs.status = 'Paid') AS paid,
          (SELECT COUNT(*) FROM loans WHERE borrower_id = $1 AND status = 'Closed') AS closed,
          (SELECT COALESCE(SUM(amount::float8 * (interest_rate::float8/1200) / NULLIF(1 - POWER(1 + interest_rate::float8/1200, -tenor), 0)), 0)
             FROM loans WHERE borrower_id = $1 AND id <> $2 AND status = 'Disbursed') AS other_emi,
          (SELECT COALESCE(SUM(appraised_value), 0)::float8 FROM collateral WHERE loan_id = $2) AS collateral,
          (SELECT COUNT(*) FROM guarantors WHERE loan_id = $2 OR (loan_id IS NULL AND borrower_id = $1)) AS guarantors
        "#,
    )
    .bind(borrower_id)
    .bind(loan_id)
    .fetch_one(pool)
    .await?;

    let overdue: i64 = hist.get("overdue");
    let paid: i64 = hist.get("paid");
    let closed: i64 = hist.get("closed");
    let other_emi: f64 = hist.get("other_emi");
    let collateral: f64 = hist.get("collateral");
    let guarantors: i64 = hist.get("guarantors");

    let mut factors = Vec::new();
    let mut score: i64 = 500;
    let mut add = |name: &str, points: i64, detail: String| {
        score += points;
        factors.push(serde_json::json!({ "factor": name, "points": points, "detail": detail }));
    };

    add("KYC verification", match kyc.as_str() { "approved" => 100, "rejected" => -150, _ => 0 },
        format!("KYC status is '{}'", kyc));

    let dti = income.filter(|i| *i > 0.0).map(|i| (this_emi + other_emi) / i * 100.0);
    match dti {
        Some(d) => add("Debt-to-income", if d <= 30.0 { 100 } else if d <= 50.0 { 40 } else { -80 },
            format!("Installments of {:.2}/month against income of {:.2} ({:.1}%)", this_emi + other_emi, income.unwrap_or(0.0), d)),
        None => add("Debt-to-income", 0, "Monthly income not recorded for this borrower".to_string()),
    }

    if paid + overdue == 0 {
        add("Repayment history", 0, "No previous repayment history".to_string());
    } else {
        add("Repayment history", (paid.min(12) * 5) - (overdue * 40).min(200),
            format!("{} installments paid, {} overdue on other loans", paid, overdue));
    }
    add("Closed loans", (closed * 30).min(90), format!("{} loan(s) fully repaid", closed));

    let coverage = if amount > 0.0 { collateral / amount * 100.0 } else { 0.0 };
    add("Collateral cover", if coverage >= 100.0 { 60 } else if coverage >= 50.0 { 30 } else { 0 },
        format!("Collateral appraised at {:.2} ({:.0}% of the loan)", collateral, coverage));
    add("Guarantors", (guarantors * 20).min(40), format!("{} guarantor(s)", guarantors));

    let score = score.clamp(300, 850);
    let grade = if score >= 700 { "Excellent" } else if score >= 600 { "Good" } else if score >= 500 { "Fair" } else { "Poor" };
    let meets = score >= min_score as i64;
    let recommendation = if kyc == "rejected" || !meets { "Decline" } else if kyc != "approved" || dti.map_or(true, |d| d > 50.0) { "Review" } else { "Approve" };

    Ok(serde_json::json!({
        "loanId": loan_id,
        "creditScore": score,
        "grade": grade,
        "riskAssessment": if score >= 600 { "Low Risk" } else if score >= 500 { "Moderate Risk" } else { "High Risk" },
        "factors": factors,
        "monthlyIncome": income,
        "monthlyPayment": (this_emi * 100.0).round() / 100.0,
        "otherMonthlyObligations": (other_emi * 100.0).round() / 100.0,
        "debtToIncome": dti.map(|d| (d * 10.0).round() / 10.0),
        "kycStatus": kyc,
        "productMinimumScore": min_score,
        "meetsProductMinimum": meets,
        "recommendation": recommendation,
    }))
}


#[utoipa::path(
    put,
    path = "/api/v1/loans/{id}",
    params(("id" = String, Path, description = "Loan ID")),
    request_body = UpdateLoanRequest,
    responses((status = 200, description = "Loan updated successfully", body = ApiResponse<Loan>)),
    tag = "Loans"
)]
#[put("/{id}")]
pub async fn update_loan(
    pool: web::Data<PgPool>,
    path: web::Path<String>,
    payload: web::Json<UpdateLoanRequest>,
) -> Result<impl Responder, AppError> {
    let id = parse_loan_id(path.into_inner())?;
    let current = fetch_loan(pool.get_ref(), id).await?;
    if current.status != "Pending" {
        return Err(AppError::BadRequest(format!("Only Pending loans can be edited (current status: {})", current.status)));
    }
    if matches!(payload.amount, Some(a) if a <= 0.0) {
        return Err(AppError::BadRequest("Amount must be greater than 0".to_string()));
    }
    if matches!(payload.tenor, Some(t) if t < 1.0 || t.fract() != 0.0) {
        return Err(AppError::BadRequest("Tenor must be a whole number of months, at least 1".to_string()));
    }
    if matches!(payload.interest_rate, Some(r) if r < 0.0) {
        return Err(AppError::BadRequest("Interest rate cannot be negative".to_string()));
    }
    validate_against_product(
        pool.get_ref(),
        current.product_id,
        payload.amount.unwrap_or(current.amount),
        payload.tenor.unwrap_or(current.tenor as f64),
        payload.interest_rate.unwrap_or(current.interest_rate),
    ).await?;

    sqlx::query(
        r#"
        UPDATE loans SET
            amount = COALESCE($2, amount),
            tenor = COALESCE($3, tenor),
            interest_rate = COALESCE($4, interest_rate),
            purpose = COALESCE($5, purpose),
            updated_at = NOW()
        WHERE id = $1
        "#,
    )
    .bind(id)
    .bind(payload.amount)
    .bind(payload.tenor.map(|t| t as i32))
    .bind(payload.interest_rate)
    .bind(&payload.purpose)
    .execute(pool.get_ref())
    .await?;

    let loan = fetch_loan(pool.get_ref(), id).await?;
    Ok(HttpResponse::Ok().json(ApiResponse::success(loan, "Loan updated successfully")))
}

#[utoipa::path(
    post,
    path = "/api/v1/loans/{id}/reject",
    params(("id" = String, Path, description = "Loan ID")),
    request_body = RejectLoanRequest,
    responses((status = 200, description = "Loan rejected", body = ApiResponse<Loan>)),
    tag = "Loans"
)]
#[post("/{id}/reject")]
pub async fn reject_loan(
    pool: web::Data<PgPool>,
    path: web::Path<String>,
    payload: Option<web::Json<RejectLoanRequest>>,
) -> Result<impl Responder, AppError> {
    let id = parse_loan_id(path.into_inner())?;
    let current = fetch_loan(pool.get_ref(), id).await?;
    if current.status != "Pending" && current.status != "Approved" {
        return Err(AppError::BadRequest(format!("Only Pending or Approved loans can be rejected (current status: {})", current.status)));
    }

    sqlx::query("UPDATE loans SET status = 'Rejected', updated_at = NOW() WHERE id = $1")
        .bind(id)
        .execute(pool.get_ref())
        .await?;

    if let Some(reason) = payload.and_then(|p| p.into_inner().reason).filter(|r| !r.trim().is_empty()) {
        log::info!("Loan {} rejected: {}", id, reason);
    }

    let loan = fetch_loan(pool.get_ref(), id).await?;
    Ok(HttpResponse::Ok().json(ApiResponse::success(loan, "Loan rejected successfully")))
}

#[utoipa::path(
    get,
    path = "/api/v1/loans/{id}/schedule",
    params(("id" = String, Path, description = "Loan ID")),
    responses((status = 200, description = "Repayment schedule", body = ApiResponse<Vec<ScheduleInstallment>>)),
    tag = "Loans"
)]
#[get("/{id}/schedule")]
pub async fn get_loan_schedule(
    pool: web::Data<PgPool>,
    path: web::Path<String>,
) -> Result<impl Responder, AppError> {
    let id = parse_loan_id(path.into_inner())?;
    fetch_loan(pool.get_ref(), id).await?;

    let schedule = sqlx::query_as::<_, ScheduleInstallment>(
        r#"
        SELECT id, loan_id, installment_no, due_date,
               principal::float8 as principal, interest::float8 as interest,
               total_payment::float8 as total_payment, balance::float8 as balance, status
        FROM repayment_schedules
        WHERE loan_id = $1
        ORDER BY installment_no ASC
        "#,
    )
    .bind(id)
    .fetch_all(pool.get_ref())
    .await?;

    Ok(HttpResponse::Ok().json(ApiResponse::success(schedule, "Repayment schedule retrieved successfully")))
}

fn csv_field(v: &str) -> String {
    if v.contains(',') || v.contains('"') || v.contains('\n') {
        format!("\"{}\"", v.replace('"', "\"\""))
    } else {
        v.to_string()
    }
}

#[utoipa::path(
    get,
    path = "/api/v1/loans/export",
    params(
        ("status" = Option<String>, Query, description = "Filter by status"),
        ("type" = Option<String>, Query, description = "Filter by loan type")
    ),
    responses((status = 200, description = "CSV export of loans", content_type = "text/csv", body = String)),
    tag = "Loans"
)]
#[get("/export")]
pub async fn export_loans(
    pool: web::Data<PgPool>,
    query: web::Query<ExportLoansQuery>,
) -> Result<impl Responder, AppError> {
    let status = query.status.clone().filter(|s| !s.is_empty());
    let loan_type = query.loan_type.clone().filter(|s| !s.is_empty());

    let loans = sqlx::query_as::<_, Loan>(&format!(
        "{} WHERE ($1::text IS NULL OR l.status = $1) AND ($2::text IS NULL OR lp.type = $2) ORDER BY l.created_at DESC",
        LOAN_SELECT
    ))
    .bind(status)
    .bind(loan_type)
    .fetch_all(pool.get_ref())
    .await?;

    let mut csv = String::from("Loan ID,Borrower,Email,Phone,Type,Amount,Tenor (months),Interest Rate,Status,Application Date,Approval Date,Disbursement Date,Purpose\n");
    for l in loans {
        let row = [
            l.id.to_string(),
            l.customer_name,
            l.customer_email,
            l.customer_phone,
            l.r#type,
            format!("{:.2}", l.amount),
            l.tenor.to_string(),
            format!("{:.2}", l.interest_rate),
            l.status,
            l.application_date.format("%Y-%m-%d").to_string(),
            l.approval_date.map(|d| d.format("%Y-%m-%d").to_string()).unwrap_or_default(),
            l.disbursement_date.map(|d| d.format("%Y-%m-%d").to_string()).unwrap_or_default(),
            l.purpose.unwrap_or_default(),
        ];
        csv.push_str(&row.iter().map(|f| csv_field(f)).collect::<Vec<_>>().join(","));
        csv.push('\n');
    }

    Ok(HttpResponse::Ok()
        .content_type("text/csv; charset=utf-8")
        .insert_header(("Content-Disposition", "attachment; filename=\"loans.csv\""))
        .body(csv))
}

/// Reject loans outside the product's configured amount, tenor and rate ranges.
async fn validate_against_product(pool: &PgPool, product_id: Uuid, amount: f64, tenor: f64, rate: f64) -> Result<(), AppError> {
    let p = sqlx::query(
        r#"SELECT name, status, min_loan_amount::float8 AS amin, max_loan_amount::float8 AS amax,
                  tenor_min_months, tenor_max_months,
                  interest_rate_min::float8 AS rmin, interest_rate_max::float8 AS rmax
           FROM loan_products WHERE id = $1"#,
    )
    .bind(product_id)
    .fetch_optional(pool)
    .await?
    .ok_or_else(|| AppError::NotFound("Loan product not found".to_string()))?;

    let name: String = p.get("name");
    if p.get::<String, _>("status") != "Active" {
        return Err(AppError::BadRequest(format!("Loan product '{}' is not active", name)));
    }
    let (amin, amax): (f64, f64) = (p.get("amin"), p.get("amax"));
    let (tmin, tmax): (i32, i32) = (p.get("tenor_min_months"), p.get("tenor_max_months"));
    let (rmin, rmax): (f64, f64) = (p.get("rmin"), p.get("rmax"));
    if amount < amin || amount > amax {
        return Err(AppError::BadRequest(format!("Amount must be between {:.2} and {:.2} for {}", amin, amax, name)));
    }
    if tenor < tmin as f64 || tenor > tmax as f64 {
        return Err(AppError::BadRequest(format!("Tenor must be between {} and {} months for {}", tmin, tmax, name)));
    }
    if rate < rmin || rate > rmax {
        return Err(AppError::BadRequest(format!("Interest rate must be between {}% and {}% for {}", rmin, rmax, name)));
    }
    Ok(())
}
