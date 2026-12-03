use actix_web::{get, post, web, HttpResponse, Responder};
use crate::models::response::ApiResponse;
use crate::error::AppError;
use sqlx::{PgPool, Row};
use uuid::Uuid;
use serde::{Serialize, Deserialize};
use chrono::{DateTime, Utc, NaiveDate};

#[derive(Debug, Serialize, sqlx::FromRow, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct GeneralLedgerEntry {
    pub id: Uuid,
    pub date: NaiveDate,
    pub account_code: String,
    pub account_name: String,
    pub debit: f64,
    pub credit: f64,
    pub reference: String,
    pub description: String,
    pub module: String,
}

#[derive(Debug, Serialize, sqlx::FromRow, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct OtherIncome {
    pub id: Uuid,
    pub category: String,
    pub description: String,
    pub related_loan_id: Option<Uuid>,
    pub related_borrower_id: Option<Uuid>,
    pub amount: f64,
    pub date: NaiveDate,
    pub gl_account: String,
    pub reference: String,
    pub status: String,
    pub recorded_by: String,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Serialize, sqlx::FromRow, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct TrialBalance {
    pub account_code: String,
    pub account_name: String,
    pub debit: f64,
    pub credit: f64,
    pub balance: f64,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct FinancialStatement {
    pub period: String,
    pub total_assets: f64,
    pub total_liabilities: f64,
    pub total_equity: f64,
    pub total_income: f64,
    pub total_expenses: f64,
    pub net_profit: f64,
    // Components, so the totals can be explained
    pub ledger_assets: f64,
    pub loans_receivable: f64,
    pub ledger_liabilities: f64,
    pub customer_deposits: f64,
    pub interest_income: f64,
    pub other_income: f64,
}

/// One place that computes the institution's figures, used by both the
/// statements and the KPI endpoints so they always agree.
///  - Assets: ledger accounts 1xxx (debit - credit); loans receivable (1201) is shown separately
///  - Liabilities: ledger accounts 2xxx (credit - debit); customer deposits (2101) shown separately
///  - Equity: assets - liabilities
///  - Income: ledger accounts 4xxx; interest on loans (4001) shown separately from other income
///  - Expenses: ledger accounts 5xxx (approved/paid expenses, interest on savings)
async fn compute_financials(pool: &PgPool) -> Result<FinancialStatement, AppError> {
    let r = sqlx::query(
        r#"
        SELECT
          (SELECT COALESCE(SUM(debit) - SUM(credit), 0)::float8 FROM general_ledger_entries WHERE account_code LIKE '1%' AND account_code <> '1201') AS ledger_assets,
          (SELECT COALESCE(SUM(credit) - SUM(debit), 0)::float8 FROM general_ledger_entries WHERE account_code LIKE '2%' AND account_code <> '2101') AS ledger_liabilities,
          (SELECT COALESCE(SUM(debit) - SUM(credit), 0)::float8 FROM general_ledger_entries WHERE account_code = '1201') AS loans_receivable,
          (SELECT COALESCE(SUM(credit) - SUM(debit), 0)::float8 FROM general_ledger_entries WHERE account_code = '2101') AS customer_deposits,
          (SELECT COALESCE(SUM(credit) - SUM(debit), 0)::float8 FROM general_ledger_entries WHERE account_code = '4001') AS interest_income,
          (SELECT COALESCE(SUM(credit) - SUM(debit), 0)::float8 FROM general_ledger_entries WHERE account_code LIKE '4%' AND account_code <> '4001') AS other_income,
          (SELECT COALESCE(SUM(debit) - SUM(credit), 0)::float8 FROM general_ledger_entries WHERE account_code LIKE '5%') AS expenses
        "#,
    )
    .fetch_one(pool)
    .await?;

    let ledger_assets: f64 = r.get("ledger_assets");
    let loans_receivable: f64 = r.get("loans_receivable");
    let ledger_liabilities: f64 = r.get("ledger_liabilities");
    let customer_deposits: f64 = r.get("customer_deposits");
    let interest_income: f64 = r.get("interest_income");
    let other_income: f64 = r.get("other_income");
    let total_expenses: f64 = r.get("expenses");

    let total_assets = ledger_assets + loans_receivable;
    let total_liabilities = ledger_liabilities + customer_deposits;
    let total_income = interest_income + other_income;
    Ok(FinancialStatement {
        period: format!("As of {}", Utc::now().format("%Y-%m-%d")),
        total_assets,
        total_liabilities,
        total_equity: total_assets - total_liabilities,
        total_income,
        total_expenses,
        net_profit: total_income - total_expenses,
        ledger_assets,
        loans_receivable,
        ledger_liabilities,
        customer_deposits,
        interest_income,
        other_income,
    })
}

#[derive(Debug, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct RecordTransactionRequest {
    pub account_code: String,
    pub account_name: String,
    pub debit: f64,
    pub credit: f64,
    pub reference: String,
    pub description: String,
    pub module: String,
}

#[derive(Debug, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct RecordIncomeRequest {
    pub category: String,
    pub description: String,
    pub related_loan_id: Option<Uuid>,
    pub related_borrower_id: Option<Uuid>,
    pub amount: f64,
    pub gl_account: String,
    pub reference: Option<String>,
    pub status: Option<String>,
    /// Ignored if sent: the server records the signed-in user.
    #[serde(default)]
    pub recorded_by: Option<String>,
}

#[derive(Debug, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpdateIncomeStatusRequest {
    pub status: String,
}

#[utoipa::path(
    get,
    path = "/api/v1/accounting/ledger",
    responses(
        (status = 200, description = "General ledger entries", body = ApiResponse<Vec<GeneralLedgerEntry>>)
    ),
    tag = "Accounting"
)]
#[get("/ledger")]
pub async fn get_ledger(
    pool: web::Data<PgPool>,
) -> Result<impl Responder, AppError> {
    let entries = sqlx::query_as::<_, GeneralLedgerEntry>(
        r#"
        SELECT 
            id, date, account_code, account_name, debit::float8 as debit, 
            credit::float8 as credit, reference, description, module
        FROM general_ledger_entries
        ORDER BY date DESC, created_at DESC
        "#,
    )
    .fetch_all(pool.get_ref())
    .await?;

    Ok(HttpResponse::Ok().json(ApiResponse::success(entries, "General ledger entries retrieved successfully")))
}

#[utoipa::path(
    get,
    path = "/api/v1/accounting/statements",
    responses(
        (status = 200, description = "Financial statements", body = ApiResponse<FinancialStatement>)
    ),
    tag = "Accounting"
)]
#[get("/statements")]
pub async fn get_statements(
    pool: web::Data<PgPool>,
) -> Result<impl Responder, AppError> {
    let statement = compute_financials(pool.get_ref()).await?;

    Ok(HttpResponse::Ok().json(ApiResponse::success(statement, "Financial statements retrieved successfully")))
}

#[utoipa::path(
    post,
    path = "/api/v1/accounting/other-income",
    responses(
        (status = 201, description = "Non-loan revenue recorded", body = ApiResponse<OtherIncome>)
    ),
    tag = "Accounting"
)]
#[post("/other-income")]
pub async fn record_other_income(
    pool: web::Data<PgPool>,
    user: crate::middleware::auth::AuthenticatedUser,
    payload: web::Json<RecordIncomeRequest>,
) -> Result<impl Responder, AppError> {
    let income = record_income_inner(pool.get_ref(), &payload, &user.email).await?;
    Ok(HttpResponse::Created().json(ApiResponse::success(income, "Other income recorded successfully")))
}

// OTHER-INCOME ENDPOINTS
#[utoipa::path(
    get,
    path = "/api/v1/other-income",
    responses(
        (status = 200, description = "Get income records", body = ApiResponse<Vec<OtherIncome>>)
    ),
    tag = "Other Income"
)]
#[get("")]
pub async fn get_income_records(
    pool: web::Data<PgPool>,
) -> Result<impl Responder, AppError> {
    let incomes = sqlx::query_as::<_, OtherIncome>(
        r#"
        SELECT 
            id, category, description, related_loan_id, related_borrower_id, 
            amount::float8 as amount, date, gl_account, reference, status, 
            recorded_by, created_at
        FROM other_incomes
        ORDER BY date DESC
        "#
    )
    .fetch_all(pool.get_ref())
    .await?;

    Ok(HttpResponse::Ok().json(ApiResponse::success(incomes, "Income records retrieved successfully")))
}

#[utoipa::path(
    get,
    path = "/api/v1/other-income/{id}",
    responses(
        (status = 200, description = "Get income record by ID", body = ApiResponse<OtherIncome>)
    ),
    tag = "Other Income"
)]
#[get("/{id}")]
pub async fn get_income_by_id(
    pool: web::Data<PgPool>,
    path: web::Path<String>,
) -> Result<impl Responder, AppError> {
    let id = Uuid::parse_str(&path.into_inner())
        .map_err(|_| AppError::BadRequest("Invalid income record ID format".to_string()))?;

    let income = sqlx::query_as::<_, OtherIncome>(
        r#"
        SELECT 
            id, category, description, related_loan_id, related_borrower_id, 
            amount::float8 as amount, date, gl_account, reference, status, 
            recorded_by, created_at
        FROM other_incomes
        WHERE id = $1
        "#
    )
    .bind(id)
    .fetch_optional(pool.get_ref())
    .await?
    .ok_or_else(|| AppError::NotFound("Income record not found".to_string()))?;

    Ok(HttpResponse::Ok().json(ApiResponse::success(income, "Income record retrieved successfully")))
}

async fn record_income_inner(
    pool: &PgPool,
    payload: &RecordIncomeRequest,
    recorded_by: &str,
) -> Result<OtherIncome, AppError> {
    if payload.amount <= 0.0 {
        return Err(AppError::BadRequest("Amount must be positive".to_string()));
    }

    crate::db::ledger::other_income_account(payload.gl_account.trim())?;

    let status = match payload.status.as_deref() {
        None | Some("") => "Recorded".to_string(),
        Some(v) => crate::error::require_one_of("status", v, &["Recorded", "Verified", "Posted"])?,
    };

    // Ensure the reference number is unique, especially when using default mock values like "string"
    let reference = match &payload.reference {
        Some(ref_val) if ref_val != "string" && !ref_val.trim().is_empty() => {
            let ref_exists = sqlx::query_scalar::<_, bool>(
                "SELECT EXISTS(SELECT 1 FROM other_incomes WHERE reference = $1)"
            )
            .bind(ref_val)
            .fetch_one(pool)
            .await?;
            
            if ref_exists {
                format!("{}-{}", ref_val, &Uuid::new_v4().to_string()[..8].to_uppercase())
            } else {
                ref_val.clone()
            }
        }
        _ => format!("INC-{}", &Uuid::new_v4().to_string()[..8].to_uppercase()),
    };

    // Validate related borrower/loan references
    if let Some(borrower_id) = payload.related_borrower_id {
        let borrower_exists = sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT 1 FROM borrowers WHERE id = $1)"
        )
        .bind(borrower_id)
        .fetch_one(pool)
        .await?;
        
        if !borrower_exists {
            return Err(AppError::NotFound("Related borrower not found".to_string()));
        }
    }

    if let Some(loan_id) = payload.related_loan_id {
        let loan_exists = sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT 1 FROM loans WHERE id = $1)"
        )
        .bind(loan_id)
        .fetch_one(pool)
        .await?;
        
        if !loan_exists {
            return Err(AppError::NotFound("Related loan not found".to_string()));
        }
    }

    let mut tx = pool.begin().await?;
    let income = sqlx::query_as::<_, OtherIncome>(
        r#"
        INSERT INTO other_incomes (
            category, description, related_loan_id, related_borrower_id, 
            amount, gl_account, reference, status, recorded_by
        ) VALUES (
            $1, $2, $3, $4, $5, $6, $7, $8, $9
        ) RETURNING 
            id, category, description, related_loan_id, related_borrower_id, 
            amount::float8 as amount, date, gl_account, reference, status, 
            recorded_by, created_at
        "#
    )
    .bind(&payload.category)
    .bind(&payload.description)
    .bind(payload.related_loan_id)
    .bind(payload.related_borrower_id)
    .bind(payload.amount)
    .bind(payload.gl_account.trim())
    .bind(&reference)
    .bind(&status)
    .bind(recorded_by)
    .fetch_one(&mut *tx)
    .await?;

    // A record created as Posted goes straight to the ledger
    crate::db::ledger::sync_other_income(&mut tx, income.id, Utc::now().date_naive()).await?;
    tx.commit().await?;

    Ok(income)
}

#[utoipa::path(
    post,
    path = "/api/v1/other-income",
    responses(
        (status = 201, description = "Record other income", body = ApiResponse<OtherIncome>)
    ),
    tag = "Other Income"
)]
#[post("")]
pub async fn record_income(
    pool: web::Data<PgPool>,
    user: crate::middleware::auth::AuthenticatedUser,
    payload: web::Json<RecordIncomeRequest>,
) -> Result<impl Responder, AppError> {
    let income = record_income_inner(pool.get_ref(), &payload, &user.email).await?;
    Ok(HttpResponse::Created().json(ApiResponse::success(income, "Other income recorded successfully")))
}


#[utoipa::path(
    post,
    path = "/api/v1/other-income/{id}/status",
    responses(
        (status = 200, description = "Update income status", body = ApiResponse<OtherIncome>)
    ),
    tag = "Other Income"
)]
#[post("/{id}/status")]
pub async fn update_income_status(
    pool: web::Data<PgPool>,
    path: web::Path<String>,
    payload: web::Json<UpdateIncomeStatusRequest>,
) -> Result<impl Responder, AppError> {
    let id = Uuid::parse_str(&path.into_inner())
        .map_err(|_| AppError::BadRequest("Invalid income record ID format".to_string()))?;

    let mut tx = pool.begin().await?;

    // Lock the record so concurrent status changes are applied one at a time
    let current_status: String = sqlx::query_scalar("SELECT status FROM other_incomes WHERE id = $1 FOR UPDATE")
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| AppError::NotFound("Income record not found".to_string()))?;

    let target_status = crate::error::require_one_of("status", payload.status.as_str(), &["Recorded", "Verified", "Post", "Posted"])?;
    let target_status = if target_status == "Post" { "Posted".to_string() } else { target_status };

    // Posted is final: the income is in the ledger
    if current_status == "Posted" && target_status != "Posted" {
        return Err(AppError::BadRequest(format!(
            "Posted income cannot be moved back to {}; record a correcting entry instead",
            target_status
        )));
    }

    let updated = sqlx::query_as::<_, OtherIncome>(
        r#"
        UPDATE other_incomes 
        SET status = $1, updated_at = NOW() 
        WHERE id = $2
        RETURNING 
            id, category, description, related_loan_id, related_borrower_id, 
            amount::float8 as amount, date, gl_account, reference, status, 
            recorded_by, created_at
        "#,
    )
    .bind(&target_status)
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| AppError::NotFound("Income record not found".to_string()))?;

    // Posts Dr Cash / Cr income account once the record is Posted
    crate::db::ledger::sync_other_income(&mut tx, id, Utc::now().date_naive()).await?;

    tx.commit().await?;

    Ok(HttpResponse::Ok().json(ApiResponse::success(updated, "Income status updated successfully")))
}

#[utoipa::path(
    get,
    path = "/api/v1/other-income/summary",
    responses(
        (status = 200, description = "Get income summary", body = ApiResponse<serde_json::Value>)
    ),
    tag = "Other Income"
)]
#[get("/summary")]
pub async fn get_income_summary(
    pool: web::Data<PgPool>,
) -> Result<impl Responder, AppError> {
    let total_income: f64 = sqlx::query_scalar::<_, f64>(
        "SELECT COALESCE(SUM(amount)::float8, 0.0) FROM other_incomes"
    )
    .fetch_one(pool.get_ref())
    .await?;

    let posted_amount: f64 = sqlx::query_scalar::<_, f64>(
        "SELECT COALESCE(SUM(amount)::float8, 0.0) FROM other_incomes WHERE status = 'Posted'"
    )
    .fetch_one(pool.get_ref())
    .await?;

    // Category breakdown
    let rows = sqlx::query(
        "SELECT category, SUM(amount)::float8 as total FROM other_incomes GROUP BY category"
    )
    .fetch_all(pool.get_ref())
    .await?;

    let mut by_category = serde_json::Map::new();
    for row in rows {
        let cat: String = row.get("category");
        let total: f64 = row.get("total");
        by_category.insert(cat, serde_json::json!(total));
    }

    Ok(HttpResponse::Ok().json(ApiResponse::success(
        serde_json::json!({
            "totalIncome": total_income,
            "byCategory": by_category,
            "postedAmount": posted_amount
        }),
        "Income summary retrieved successfully"
    )))
}

// FRONTEND COMPATIBLE ENDPOINTS UNDER /api/accounting
#[utoipa::path(
    get,
    path = "/api/v1/accounting/trial-balance",
    responses(
        (status = 200, description = "Get trial balance", body = ApiResponse<Vec<TrialBalance>>)
    ),
    tag = "Accounting"
)]
#[get("/trial-balance")]
pub async fn get_trial_balance(
    pool: web::Data<PgPool>,
) -> Result<impl Responder, AppError> {
    let rows = sqlx::query_as::<_, TrialBalance>(
        r#"
        SELECT 
            account_code, account_name, 
            SUM(debit)::float8 as debit, SUM(credit)::float8 as credit,
            (SUM(debit) - SUM(credit))::float8 as balance
        FROM general_ledger_entries
        GROUP BY account_code, account_name
        ORDER BY account_code ASC
        "#,
    )
    .fetch_all(pool.get_ref())
    .await?;

    Ok(HttpResponse::Ok().json(ApiResponse::success(rows, "Trial balance retrieved successfully")))
}

#[utoipa::path(
    post,
    path = "/api/v1/accounting/entries",
    responses(
        (status = 201, description = "Record general ledger transaction", body = ApiResponse<GeneralLedgerEntry>)
    ),
    tag = "Accounting"
)]
#[post("/entries")]
pub async fn record_transaction(
    pool: web::Data<PgPool>,
    payload: web::Json<RecordTransactionRequest>,
) -> Result<impl Responder, AppError> {
    let entry = sqlx::query_as::<_, GeneralLedgerEntry>(
        r#"
        INSERT INTO general_ledger_entries (account_code, account_name, debit, credit, reference, description, module)
        VALUES ($1, $2, $3, $4, $5, $6, $7)
        RETURNING id, date, account_code, account_name, debit::float8 as debit, credit::float8 as credit, reference, description, module
        "#
    )
    .bind(&payload.account_code)
    .bind(&payload.account_name)
    .bind(payload.debit)
    .bind(payload.credit)
    .bind(&payload.reference)
    .bind(&payload.description)
    .bind(&payload.module)
    .fetch_one(pool.get_ref())
    .await?;

    Ok(HttpResponse::Created().json(ApiResponse::success(entry, "Transaction recorded in general ledger successfully")))
}

#[utoipa::path(
    get,
    path = "/api/v1/accounting/kpi",
    responses(
        (status = 200, description = "Get accounting KPIs", body = ApiResponse<serde_json::Value>)
    ),
    tag = "Accounting"
)]
#[get("/kpi")]
pub async fn get_accounting_kpi(
    pool: web::Data<PgPool>,
) -> Result<impl Responder, AppError> {
    let f = compute_financials(pool.get_ref()).await?;
    Ok(HttpResponse::Ok().json(ApiResponse::success(
        serde_json::json!({
            "totalAssets": f.total_assets,
            "totalLiabilities": f.total_liabilities,
            "equity": f.total_equity,
            "totalIncome": f.total_income,
            "netIncome": f.net_profit,
            "operatingExpenses": f.total_expenses,
            "loansReceivable": f.loans_receivable,
            "customerDeposits": f.customer_deposits
        }),
        "Accounting KPIs retrieved successfully"
    )))
}
