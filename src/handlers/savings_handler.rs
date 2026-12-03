use actix_web::{get, post, web, HttpResponse, Responder};
use crate::models::response::ApiResponse;
use crate::error::AppError;
use sqlx::{PgPool, Row};
use uuid::Uuid;
use serde::{Serialize, Deserialize};
use chrono::{DateTime, Utc};

#[derive(Debug, Serialize, sqlx::FromRow, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SavingsAccount {
    pub id: Uuid,
    pub account_number: String,
    pub customer_id: Uuid,
    pub customer_name: String,
    pub account_type: String,
    pub balance: f64,
    pub interest_rate: f64,
    pub status: String,
    pub opened_date: DateTime<Utc>,
    pub last_transaction_date: Option<DateTime<Utc>>,
    /// The customer's CIF ID and branch, so the account can be traced to its owner
    pub customer_cif: String,
    pub branch_name: Option<String>,
}

/// Columns for `SavingsAccount`, shared by the list and single-account queries.
const ACCOUNT_SELECT: &str = r#"
    SELECT
        sa.id, sa.account_number, sa.borrower_id AS customer_id,
        (b.first_name || ' ' || b.last_name) AS customer_name,
        sa.account_type, sa.balance::float8 AS balance,
        sa.interest_rate::float8 AS interest_rate, sa.status, sa.opened_date,
        sa.last_transaction_date, b.cif_id AS customer_cif, br.name AS branch_name
    FROM savings_accounts sa
    JOIN borrowers b ON sa.borrower_id = b.id
    LEFT JOIN branches br ON br.id = b.branch_id
"#;

fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

#[derive(Debug, Serialize, sqlx::FromRow, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SavingsTransaction {
    pub id: Uuid,
    pub account_id: Uuid,
    pub r#type: String,
    pub amount: f64,
    pub balance_after: f64,
    pub transaction_date: DateTime<Utc>,
    pub reference: String,
}

#[derive(Debug, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct TransactionRequest {
    pub amount: f64,
}

#[derive(Debug, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateAccountRequest {
    pub customer_id: Uuid,
    pub account_type: String,
    pub interest_rate: Option<f64>,
}

/// Default rate for new savings accounts (system setting
/// `default_savings_interest_rate`), shared by the Savings module and onboarding.
pub(crate) async fn default_interest_rate(pool: &PgPool) -> Result<f64, AppError> {
    let value: Option<String> = sqlx::query_scalar(
        "SELECT value FROM system_settings WHERE key = 'default_savings_interest_rate'",
    )
    .fetch_optional(pool)
    .await?;
    Ok(value
        .and_then(|v| v.trim().parse::<f64>().ok())
        .filter(|r| r.is_finite() && *r >= 0.0)
        .unwrap_or(3.5))
}

/// Post a deposit or withdrawal against an account atomically. Only Active
/// accounts accept transactions; withdrawals cannot overdraw.
async fn post_transaction(pool: &PgPool, account_id: Uuid, kind: &str, amount: f64) -> Result<SavingsTransaction, AppError> {
    // Money is kept to the kobo: round first, then require at least 0.01
    let amount = round2(amount);
    if !amount.is_finite() || amount < 0.01 {
        return Err(AppError::BadRequest(format!("{} amount must be at least 0.01", kind)));
    }
    let mut tx = pool.begin().await?;

    let row = sqlx::query("SELECT balance::float8 AS balance, status, account_number FROM savings_accounts WHERE id = $1 FOR UPDATE")
        .bind(account_id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| AppError::NotFound("Savings account not found".to_string()))?;
    let current_balance: f64 = sqlx::Row::get(&row, "balance");
    let status: String = sqlx::Row::get(&row, "status");
    let account_number: String = sqlx::Row::get(&row, "account_number");
    if status != "Active" {
        return Err(AppError::BadRequest(format!("Account is {}; only Active accounts accept transactions", status)));
    }

    let (new_balance, prefix) = match kind {
        "Deposit" => (round2(current_balance + amount), "DEP"),
        "Withdrawal" => {
            if current_balance < amount {
                return Err(AppError::BadRequest(format!("Insufficient funds (balance {:.2})", current_balance)));
            }
            (round2(current_balance - amount), "WTH")
        }
        other => return Err(AppError::BadRequest(format!("Unsupported transaction type '{}'", other))),
    };

    sqlx::query("UPDATE savings_accounts SET balance = $1, last_transaction_date = NOW(), updated_at = NOW() WHERE id = $2")
        .bind(new_balance)
        .bind(account_id)
        .execute(&mut *tx)
        .await?;

    let reference = format!("{}-{}", prefix, &Uuid::new_v4().simple().to_string()[..12].to_uppercase());
    let transaction = sqlx::query_as::<_, SavingsTransaction>(
        r#"
        INSERT INTO savings_transactions (account_id, type, amount, balance_after, reference)
        VALUES ($1, $2, $3, $4, $5)
        RETURNING id, account_id, type, amount::float8 as amount, balance_after::float8 as balance_after, transaction_date, reference
        "#
    )
    .bind(account_id)
    .bind(kind)
    .bind(amount)
    .bind(new_balance)
    .bind(reference)
    .fetch_one(&mut *tx)
    .await?;

    crate::db::ledger::post_savings_transaction(
        &mut tx, account_id, transaction.id, kind, amount,
        transaction.transaction_date.date_naive(), &transaction.reference,
        &format!("{} on {}", kind, account_number),
    ).await?;

    tx.commit().await?;
    Ok(transaction)
}

#[derive(Debug, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct BulkRow {
    /// Account number (e.g. SAV-...) or account ID
    pub account: String,
    /// "Deposit" or "Withdrawal"
    pub r#type: String,
    pub amount: f64,
}

#[derive(Debug, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct BulkUploadRequest {
    pub rows: Vec<BulkRow>,
}

async fn list_accounts_inner(pool: &PgPool) -> Result<Vec<SavingsAccount>, sqlx::Error> {
    sqlx::query_as::<_, SavingsAccount>(&format!("{} ORDER BY sa.created_at DESC", ACCOUNT_SELECT))
        .fetch_all(pool)
        .await
}

async fn get_account_inner(pool: &PgPool, account_id: Uuid) -> Result<SavingsAccount, AppError> {
    sqlx::query_as::<_, SavingsAccount>(&format!("{} WHERE sa.id = $1", ACCOUNT_SELECT))
        .bind(account_id)
        .fetch_optional(pool)
        .await?
        .ok_or_else(|| AppError::NotFound("Savings account not found".to_string()))
}

async fn get_history_inner(pool: &PgPool, account_id: Uuid) -> Result<Vec<SavingsTransaction>, AppError> {
    let exists: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM savings_accounts WHERE id = $1)")
        .bind(account_id)
        .fetch_one(pool)
        .await?;
    if !exists {
        return Err(AppError::NotFound("Savings account not found".to_string()));
    }
    Ok(sqlx::query_as::<_, SavingsTransaction>(
        r#"
        SELECT
            id, account_id, type, amount::float8 as amount,
            balance_after::float8 as balance_after, transaction_date, reference
        FROM savings_transactions
        WHERE account_id = $1
        ORDER BY transaction_date DESC, created_at DESC
        "#,
    )
    .bind(account_id)
    .fetch_all(pool)
    .await?)
}

#[utoipa::path(
    get,
    path = "/api/v1/savings",
    responses(
        (status = 200, description = "List savings accounts", body = ApiResponse<Vec<SavingsAccount>>)
    ),
    tag = "Savings"
)]
#[get("")]
pub async fn list_savings_accounts(
    pool: web::Data<PgPool>,
) -> Result<impl Responder, AppError> {
    let accounts = list_accounts_inner(pool.get_ref()).await?;
    Ok(HttpResponse::Ok().json(ApiResponse::success(accounts, "Savings accounts retrieved successfully")))
}

#[utoipa::path(
    post,
    path = "/api/v1/savings/bulk-upload",
    responses(
        (status = 200, description = "Bulk deposits processed", body = ApiResponse<serde_json::Value>)
    ),
    tag = "Savings"
)]
#[post("/bulk-upload")]
pub async fn bulk_upload_deposits(
    pool: web::Data<PgPool>,
    payload: web::Json<BulkUploadRequest>,
) -> Result<impl Responder, AppError> {
    if payload.rows.is_empty() {
        return Err(AppError::BadRequest("No rows to process".to_string()));
    }
    if payload.rows.len() > 5000 {
        return Err(AppError::BadRequest("At most 5000 rows per upload".to_string()));
    }

    // Each row is posted in its own transaction so one bad row does not block the rest.
    let mut results = Vec::with_capacity(payload.rows.len());
    let (mut ok, mut failed) = (0, 0);
    for (i, row) in payload.rows.iter().enumerate() {
        let account_id = match Uuid::parse_str(row.account.trim()) {
            Ok(id) => Some(id),
            Err(_) => sqlx::query_scalar::<_, Uuid>("SELECT id FROM savings_accounts WHERE account_number = $1")
                .bind(row.account.trim())
                .fetch_optional(pool.get_ref())
                .await?,
        };
        let outcome = match account_id {
            None => Err(AppError::NotFound(format!("No savings account '{}'", row.account))),
            Some(id) => post_transaction(pool.get_ref(), id, row.r#type.trim(), row.amount).await,
        };
        match outcome {
            Ok(t) => {
                ok += 1;
                results.push(serde_json::json!({ "row": i + 1, "status": "Success", "reference": t.reference, "balanceAfter": t.balance_after }));
            }
            Err(e) => {
                failed += 1;
                let msg = match e { AppError::BadRequest(m) | AppError::NotFound(m) => m, other => other.to_string() };
                results.push(serde_json::json!({ "row": i + 1, "status": "Error", "message": msg }));
            }
        }
    }

    Ok(HttpResponse::Ok().json(ApiResponse::success(
        serde_json::json!({ "processedCount": ok, "failedCount": failed, "results": results }),
        "Bulk upload processed",
    )))
}

#[utoipa::path(
    get,
    path = "/api/v1/savings/{id}/history",
    params(
        ("id" = String, Path, description = "Account ID")
    ),
    responses(
        (status = 200, description = "Transaction history retrieved", body = ApiResponse<Vec<SavingsTransaction>>)
    ),
    tag = "Savings"
)]
#[get("/{id}/history")]
pub async fn get_account_history(
    pool: web::Data<PgPool>,
    path: web::Path<String>,
) -> Result<impl Responder, AppError> {
    let account_id = Uuid::parse_str(&path.into_inner())
        .map_err(|_| AppError::BadRequest("Invalid account ID format".to_string()))?;

    let transactions = get_history_inner(pool.get_ref(), account_id).await?;
    Ok(HttpResponse::Ok().json(ApiResponse::success(transactions, "Transaction history retrieved successfully")))
}

// FRONTEND COMPATIBLE ENDPOINTS
#[utoipa::path(
    get,
    path = "/api/v1/savings/accounts",
    responses(
        (status = 200, description = "Get accounts", body = ApiResponse<Vec<SavingsAccount>>)
    ),
    tag = "Savings"
)]
pub async fn get_accounts(
    pool: web::Data<PgPool>,
) -> Result<impl Responder, AppError> {
    let accounts = list_accounts_inner(pool.get_ref()).await?;
    Ok(HttpResponse::Ok().json(ApiResponse::success(accounts, "Savings accounts retrieved successfully")))
}

#[utoipa::path(
    get,
    path = "/api/v1/savings/accounts/{id}",
    responses(
        (status = 200, description = "Get account details", body = ApiResponse<SavingsAccount>)
    ),
    tag = "Savings"
)]
#[get("/accounts/{id}")]
pub async fn get_account(
    pool: web::Data<PgPool>,
    path: web::Path<String>,
) -> Result<impl Responder, AppError> {
    let account_id = Uuid::parse_str(&path.into_inner())
        .map_err(|_| AppError::BadRequest("Invalid account ID format".to_string()))?;

    let account = get_account_inner(pool.get_ref(), account_id).await?;

    // Totals over the account's whole history, for the account page
    let t = sqlx::query(
        r#"
        SELECT
          COUNT(*)::int8 AS transactions,
          COALESCE(SUM(amount) FILTER (WHERE type = 'Deposit'), 0)::float8 AS deposited,
          COALESCE(SUM(amount) FILTER (WHERE type = 'Withdrawal'), 0)::float8 AS withdrawn,
          COALESCE(SUM(amount) FILTER (WHERE type = 'Interest'), 0)::float8 AS interest,
          COALESCE(SUM(amount) FILTER (WHERE type = 'Fee'), 0)::float8 AS fees
        FROM savings_transactions WHERE account_id = $1
        "#,
    )
    .bind(account_id)
    .fetch_one(pool.get_ref())
    .await?;
    let mut body = serde_json::to_value(&account).map_err(|e| AppError::Internal(e.to_string()))?;
    body["summary"] = serde_json::json!({
        "transactions": t.get::<i64, _>("transactions"),
        "totalDeposited": t.get::<f64, _>("deposited"),
        "totalWithdrawn": t.get::<f64, _>("withdrawn"),
        "interestEarned": t.get::<f64, _>("interest"),
        "feesCharged": t.get::<f64, _>("fees"),
    });

    Ok(HttpResponse::Ok().json(ApiResponse::success(body, "Savings account retrieved successfully")))
}

#[utoipa::path(
    get,
    path = "/api/v1/savings/accounts/{id}/transactions",
    responses(
        (status = 200, description = "Get transactions history", body = ApiResponse<Vec<SavingsTransaction>>)
    ),
    tag = "Savings"
)]
#[get("/accounts/{id}/transactions")]
pub async fn get_transactions(
    pool: web::Data<PgPool>,
    path: web::Path<String>,
) -> Result<impl Responder, AppError> {
    let account_id = Uuid::parse_str(&path.into_inner())
        .map_err(|_| AppError::BadRequest("Invalid account ID format".to_string()))?;

    let transactions = get_history_inner(pool.get_ref(), account_id).await?;
    Ok(HttpResponse::Ok().json(ApiResponse::success(transactions, "Transaction history retrieved successfully")))
}

#[utoipa::path(
    post,
    path = "/api/v1/savings/accounts/{id}/deposit",
    responses(
        (status = 200, description = "Process deposit", body = ApiResponse<SavingsTransaction>)
    ),
    tag = "Savings"
)]
#[post("/accounts/{id}/deposit")]
pub async fn deposit(
    pool: web::Data<PgPool>,
    path: web::Path<String>,
    payload: web::Json<TransactionRequest>,
) -> Result<impl Responder, AppError> {
    let account_id = Uuid::parse_str(&path.into_inner())
        .map_err(|_| AppError::BadRequest("Invalid account ID format".to_string()))?;

    let transaction = post_transaction(pool.get_ref(), account_id, "Deposit", payload.amount).await?;

    Ok(HttpResponse::Ok().json(ApiResponse::success(transaction, "Deposit processed successfully")))
}

#[utoipa::path(
    post,
    path = "/api/v1/savings/accounts/{id}/withdraw",
    responses(
        (status = 200, description = "Process withdrawal", body = ApiResponse<SavingsTransaction>)
    ),
    tag = "Savings"
)]
#[post("/accounts/{id}/withdraw")]
pub async fn withdraw(
    pool: web::Data<PgPool>,
    path: web::Path<String>,
    payload: web::Json<TransactionRequest>,
) -> Result<impl Responder, AppError> {
    let account_id = Uuid::parse_str(&path.into_inner())
        .map_err(|_| AppError::BadRequest("Invalid account ID format".to_string()))?;

    let transaction = post_transaction(pool.get_ref(), account_id, "Withdrawal", payload.amount).await?;

    Ok(HttpResponse::Ok().json(ApiResponse::success(transaction, "Withdrawal processed successfully")))
}

#[utoipa::path(
    post,
    path = "/api/v1/savings/accounts",
    responses(
        (status = 201, description = "Create savings account", body = ApiResponse<SavingsAccount>)
    ),
    tag = "Savings"
)]
pub async fn create_account(
    pool: web::Data<PgPool>,
    payload: web::Json<CreateAccountRequest>,
) -> Result<impl Responder, AppError> {
    let status: String = sqlx::query_scalar("SELECT status FROM borrowers WHERE id = $1")
        .bind(payload.customer_id)
        .fetch_optional(pool.get_ref())
        .await?
        .ok_or_else(|| AppError::NotFound("Customer not found".to_string()))?;
    if status != "active" {
        return Err(AppError::BadRequest(format!(
            "Cannot open a savings account for a customer who is {}", status
        )));
    }

    let account_number = format!("SAV-{}", &Uuid::new_v4().to_string()[..8].to_uppercase());
    let interest_rate = match payload.interest_rate {
        Some(r) if !r.is_finite() || r < 0.0 => {
            return Err(AppError::BadRequest("Interest rate must be zero or more".to_string()))
        }
        Some(r) => r,
        None => default_interest_rate(pool.get_ref()).await?,
    };
    
    let account_type = crate::error::require_one_of("account type", payload.account_type.as_str(), &["Ordinary", "Fixed Deposit", "Goal-Based"])?;

    let account_id = sqlx::query_scalar::<_, Uuid>(
        r#"
        INSERT INTO savings_accounts (account_number, borrower_id, account_type, balance, interest_rate, status)
        VALUES ($1, $2, $3, 0.00, $4, 'Active')
        RETURNING id
        "#
    )
    .bind(&account_number)
    .bind(payload.customer_id)
    .bind(&account_type)
    .bind(interest_rate)
    .fetch_one(pool.get_ref())
    .await?;

    let new_account = get_account_inner(pool.get_ref(), account_id).await?;

    Ok(HttpResponse::Created().json(ApiResponse::success(new_account, "Savings account created successfully")))
}

#[utoipa::path(
    get,
    path = "/api/v1/savings/defaults",
    responses(
        (status = 200, description = "Defaults for new savings accounts", body = ApiResponse<serde_json::Value>)
    ),
    tag = "Savings"
)]
#[get("/defaults")]
pub async fn get_savings_defaults(
    pool: web::Data<PgPool>,
) -> Result<impl Responder, AppError> {
    let rate = default_interest_rate(pool.get_ref()).await?;
    Ok(HttpResponse::Ok().json(ApiResponse::success(
        serde_json::json!({ "interestRate": rate }),
        "Savings defaults retrieved successfully",
    )))
}

#[utoipa::path(
    get,
    path = "/api/v1/savings/kpi",
    responses(
        (status = 200, description = "Get savings KPIs", body = ApiResponse<serde_json::Value>)
    ),
    tag = "Savings"
)]
#[get("/kpi")]
pub async fn get_savings_kpi(
    pool: web::Data<PgPool>,
) -> Result<impl Responder, AppError> {
    let row = sqlx::query(
        r#"
        SELECT
            COUNT(*)::int8 AS total_accounts,
            COUNT(*) FILTER (WHERE status = 'Active')::int8 AS active_accounts,
            COUNT(*) FILTER (WHERE status = 'Dormant')::int8 AS dormant_accounts,
            COUNT(*) FILTER (WHERE status = 'Closed')::int8 AS closed_accounts,
            COALESCE(SUM(balance) FILTER (WHERE status <> 'Closed'), 0)::float8 AS total_balance,
            COALESCE(AVG(balance) FILTER (WHERE status <> 'Closed'), 0)::float8 AS average_balance,
            (SELECT COALESCE(SUM(amount), 0)::float8 FROM savings_transactions WHERE type = 'Interest') AS total_interest,
            (SELECT COALESCE(SUM(amount), 0)::float8 FROM savings_transactions
              WHERE type = 'Deposit' AND transaction_date >= date_trunc('month', NOW())) AS deposits_this_month
        FROM savings_accounts
        "#
    )
    .fetch_one(pool.get_ref())
    .await?;

    let total_balance: f64 = row.get("total_balance");
    Ok(HttpResponse::Ok().json(ApiResponse::success(
        serde_json::json!({
            "totalAccounts": row.get::<i64, _>("total_accounts"),
            "activeAccounts": row.get::<i64, _>("active_accounts"),
            "dormantAccounts": row.get::<i64, _>("dormant_accounts"),
            "closedAccounts": row.get::<i64, _>("closed_accounts"),
            "totalBalance": total_balance,
            // Kept for existing callers
            "totalSavings": total_balance,
            "averageBalance": row.get::<f64, _>("average_balance"),
            "totalInterest": row.get::<f64, _>("total_interest"),
            "depositsThisMonth": row.get::<f64, _>("deposits_this_month")
        }),
        "Savings KPIs retrieved successfully"
    )))
}
