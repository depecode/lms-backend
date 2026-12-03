use actix_web::{get, post, web, HttpResponse, Responder};
use chrono::{NaiveDate, Utc};
use serde::Deserialize;
use sqlx::{PgPool, Row};

use crate::error::AppError;
use crate::middleware::auth::AuthenticatedUser;
use crate::models::response::ApiResponse;

/// Reports that can be generated as CSV from live data.
const CATALOG: &[(&str, &str, &str, &str, &str)] = &[
    // (id, name, description, type, category)
    ("loan-portfolio", "Loan Portfolio", "Outstanding balance and days overdue for every disbursed loan", "Portfolio", "Credit"),
    ("repayments", "Repayment History", "All payments received, with borrower and method", "Collection", "Operations"),
    ("arrears", "Arrears Report", "Overdue installments with days past due", "Collection", "Credit"),
    ("savings", "Savings Accounts", "Savings balances by account and customer", "Savings", "Deposits"),
    ("expenses", "Expense Report", "Expenses by category, vendor and status", "Expense", "Finance"),
];

#[derive(Debug, Deserialize, Default, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct GenerateParams {
    pub start_date: Option<String>,
    pub end_date: Option<String>,
    pub status: Option<String>,
}

fn parse_date(v: &Option<String>, field: &str) -> Result<Option<NaiveDate>, AppError> {
    match v.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        None => Ok(None),
        // Accept plain dates and ISO timestamps (what Angular date pickers produce)
        Some(s) => NaiveDate::parse_from_str(&s[..s.len().min(10)], "%Y-%m-%d")
            .map(Some)
            .map_err(|_| AppError::BadRequest(format!("{} must be a date (YYYY-MM-DD)", field))),
    }
}

fn csv_field(v: &str) -> String {
    if v.contains(',') || v.contains('"') || v.contains('\n') {
        format!("\"{}\"", v.replace('"', "\"\""))
    } else {
        v.to_string()
    }
}

fn to_csv(header: &[&str], rows: Vec<Vec<String>>) -> String {
    let mut out = header.join(",");
    out.push('\n');
    for r in rows {
        out.push_str(&r.iter().map(|f| csv_field(f)).collect::<Vec<_>>().join(","));
        out.push('\n');
    }
    out
}

fn money(v: f64) -> String {
    format!("{:.2}", v)
}

#[utoipa::path(
    get,
    path = "/api/v1/reports/portfolio",
    responses((status = 200, description = "Loan portfolio analytics", body = ApiResponse<serde_json::Value>)),
    tag = "Reports"
)]
#[get("/portfolio")]
pub async fn get_portfolio_summary(pool: web::Data<PgPool>) -> Result<impl Responder, AppError> {
    // Outstanding = scheduled total - payments received; days overdue = oldest unpaid past-due installment
    let rows = sqlx::query(
        r#"
        WITH sched AS (
            SELECT loan_id,
                   SUM(total_payment)::float8 AS scheduled,
                   COALESCE(MAX(CURRENT_DATE - due_date) FILTER (WHERE status <> 'Paid' AND due_date < CURRENT_DATE), 0) AS days_overdue
            FROM repayment_schedules GROUP BY loan_id
        ), paid AS (
            SELECT loan_id, SUM(amount)::float8 AS paid FROM payments GROUP BY loan_id
        )
        SELECT l.id, (b.first_name || ' ' || b.last_name) AS name, l.amount::float8 AS amount,
               GREATEST(COALESCE(s.scheduled, l.amount::float8) - COALESCE(p.paid, 0), 0) AS outstanding,
               COALESCE(s.days_overdue, 0) AS days_overdue
        FROM loans l
        JOIN borrowers b ON b.id = l.borrower_id
        LEFT JOIN sched s ON s.loan_id = l.id
        LEFT JOIN paid p ON p.loan_id = l.id
        WHERE l.status = 'Disbursed'
        ORDER BY outstanding DESC
        "#,
    )
    .fetch_all(pool.get_ref())
    .await?;

    let avg_loan_size: f64 = sqlx::query_scalar(
        "SELECT COALESCE(AVG(amount), 0)::float8 FROM loans WHERE status IN ('Disbursed', 'Closed')",
    )
    .fetch_one(pool.get_ref())
    .await?;

    let (mut total, mut par30) = (0.0, 0.0);
    let mut counts = [0i64; 4]; // current, 1-30, 31-90, 90+
    let mut amounts = [0.0f64; 4];
    let mut top = Vec::new();
    for r in &rows {
        let outstanding: f64 = r.get("outstanding");
        let days: i32 = r.get("days_overdue");
        total += outstanding;
        if days > 30 {
            par30 += outstanding;
        }
        let bucket = match days {
            0 => 0,
            1..=30 => 1,
            31..=90 => 2,
            _ => 3,
        };
        counts[bucket] += 1;
        amounts[bucket] += outstanding;
        if top.len() < 10 {
            let id: uuid::Uuid = r.get("id");
            let status = match days {
                0 => "Active".to_string(),
                1..=30 => "Arrears 1-30".to_string(),
                31..=60 => "Arrears 31-60".to_string(),
                61..=90 => "Arrears 61-90".to_string(),
                _ => "Arrears 90+".to_string(),
            };
            top.push(serde_json::json!({
                "name": r.get::<String, _>("name"),
                "loanId": id,
                "loanNumber": format!("LN-{}", &id.simple().to_string()[..8].to_uppercase()),
                "outstanding": outstanding,
                "daysOverdue": days,
                "status": status,
            }));
        }
    }

    Ok(HttpResponse::Ok().json(ApiResponse::success(
        serde_json::json!({
            "totalPortfolio": total,
            "activeLoans": rows.len(),
            "portfolioAtRisk": if total > 0.0 { (par30 / total * 1000.0).round() / 10.0 } else { 0.0 },
            "avgLoanSize": avg_loan_size,
            "loansByStatus": { "active": counts[0], "early": counts[1], "sig": counts[2], "critical": counts[3] },
            "agingBuckets": { "current": amounts[0], "days1_30": amounts[1], "days31_90": amounts[2], "days90Plus": amounts[3] },
            "topBorrowers": top,
        }),
        "Portfolio analytics summary",
    )))
}

#[utoipa::path(
    get,
    path = "/api/v1/reports/savings",
    responses((status = 200, description = "Savings portfolio analytics", body = ApiResponse<serde_json::Value>)),
    tag = "Reports"
)]
#[get("/savings")]
pub async fn get_savings_summary(pool: web::Data<PgPool>) -> Result<impl Responder, AppError> {
    let totals = sqlx::query(
        r#"
        SELECT COALESCE(SUM(balance), 0)::float8 AS total,
               COUNT(*) FILTER (WHERE status = 'Active') AS active,
               COALESCE(AVG(balance) FILTER (WHERE status = 'Active'), 0)::float8 AS avg_balance,
               COUNT(*) FILTER (WHERE opened_date >= date_trunc('month', NOW())) AS new_accounts
        FROM savings_accounts
        "#,
    )
    .fetch_one(pool.get_ref())
    .await?;

    let tx = sqlx::query(
        r#"
        SELECT COALESCE(SUM(amount) FILTER (WHERE type = 'Interest'), 0)::float8 AS interest_paid,
               COALESCE(SUM(amount) FILTER (WHERE type = 'Deposit' AND transaction_date >= date_trunc('month', NOW())), 0)::float8 AS deposits,
               COALESCE(SUM(amount) FILTER (WHERE type = 'Withdrawal' AND transaction_date >= date_trunc('month', NOW())), 0)::float8 AS withdrawals
        FROM savings_transactions
        "#,
    )
    .fetch_one(pool.get_ref())
    .await?;

    let total: f64 = totals.get("total");
    let products = sqlx::query(
        "SELECT account_type, COUNT(*) AS accounts, COALESCE(SUM(balance), 0)::float8 AS total FROM savings_accounts GROUP BY account_type ORDER BY total DESC",
    )
    .fetch_all(pool.get_ref())
    .await?
    .into_iter()
    .map(|r| {
        let t: f64 = r.get("total");
        serde_json::json!({
            "name": r.get::<String, _>("account_type"),
            "accounts": r.get::<i64, _>("accounts"),
            "total": t,
            "percentage": if total > 0.0 { (t / total * 100.0).round() } else { 0.0 },
        })
    })
    .collect::<Vec<_>>();

    let top = sqlx::query(
        r#"
        SELECT (b.first_name || ' ' || b.last_name) AS name, s.account_type, s.balance::float8 AS balance, s.status,
               (EXTRACT(YEAR FROM age(NOW(), s.opened_date)) * 12 + EXTRACT(MONTH FROM age(NOW(), s.opened_date)))::int AS months_active
        FROM savings_accounts s JOIN borrowers b ON b.id = s.borrower_id
        ORDER BY s.balance DESC LIMIT 10
        "#,
    )
    .fetch_all(pool.get_ref())
    .await?
    .into_iter()
    .map(|r| serde_json::json!({
        "name": r.get::<String, _>("name"),
        "type": r.get::<String, _>("account_type"),
        "balance": r.get::<f64, _>("balance"),
        "monthsActive": r.get::<i32, _>("months_active"),
        "status": r.get::<String, _>("status"),
    }))
    .collect::<Vec<_>>();

    let deposits: f64 = tx.get("deposits");
    let withdrawals: f64 = tx.get("withdrawals");
    Ok(HttpResponse::Ok().json(ApiResponse::success(
        serde_json::json!({
            "totalDeposits": total,
            "activeAccounts": totals.get::<i64, _>("active"),
            "avgBalance": totals.get::<f64, _>("avg_balance"),
            "interestPaid": tx.get::<f64, _>("interest_paid"),
            "productData": products,
            "monthlyActivity": {
                "newAccounts": totals.get::<i64, _>("new_accounts"),
                "deposits": deposits,
                "withdrawals": withdrawals,
                "netGrowth": deposits - withdrawals,
            },
            "topSavers": top,
        }),
        "Savings portfolio summary",
    )))
}

#[utoipa::path(
    get,
    path = "/api/v1/reports/loans/stats",
    responses((status = 200, description = "Loan disbursement/repayment stats", body = ApiResponse<serde_json::Value>)),
    tag = "Reports"
)]
#[get("/loans/stats")]
pub async fn get_loan_stats(pool: web::Data<PgPool>) -> Result<impl Responder, AppError> {
    let r = sqlx::query(
        r#"
        SELECT
            (SELECT COUNT(*) FROM loans WHERE disbursement_date IS NOT NULL) AS disbursed_count,
            (SELECT COALESCE(SUM(amount), 0)::float8 FROM loans WHERE disbursement_date IS NOT NULL) AS disbursed_amount,
            (SELECT COUNT(*) FROM payments) AS payment_count,
            (SELECT COALESCE(SUM(amount), 0)::float8 FROM payments) AS repaid_amount,
            (SELECT COUNT(*) FROM loans WHERE status = 'Pending') AS pending_count,
            (SELECT COUNT(*) FROM loans WHERE status = 'Closed') AS closed_count
        "#,
    )
    .fetch_one(pool.get_ref())
    .await?;

    Ok(HttpResponse::Ok().json(ApiResponse::success(
        serde_json::json!({
            "disbursedCount": r.get::<i64, _>("disbursed_count"),
            "disbursedAmount": r.get::<f64, _>("disbursed_amount"),
            "paymentCount": r.get::<i64, _>("payment_count"),
            "repaidAmount": r.get::<f64, _>("repaid_amount"),
            "pendingCount": r.get::<i64, _>("pending_count"),
            "closedCount": r.get::<i64, _>("closed_count"),
        }),
        "Loan disbursement/repayment stats",
    )))
}

#[utoipa::path(
    post,
    path = "/api/v1/reports/export",
    responses((status = 400, description = "Use /reports/{id}/generate")),
    tag = "Reports"
)]
#[post("/export")]
pub async fn export_report() -> Result<HttpResponse, AppError> {
    Err(AppError::BadRequest(
        "Use POST /reports/{id}/generate to export a report as CSV".to_string(),
    ))
}

#[utoipa::path(
    get,
    path = "/api/v1/reports",
    responses((status = 200, description = "Available reports", body = ApiResponse<serde_json::Value>)),
    tag = "Reports"
)]
#[get("")]
pub async fn get_reports(pool: web::Data<PgPool>) -> Result<impl Responder, AppError> {
    let last = sqlx::query(
        "SELECT report_id, MAX(created_at) AS last FROM report_runs WHERE status = 'Success' GROUP BY report_id",
    )
    .fetch_all(pool.get_ref())
    .await?;
    let last: std::collections::HashMap<String, chrono::DateTime<Utc>> =
        last.into_iter().map(|r| (r.get("report_id"), r.get("last"))).collect();

    let reports: Vec<_> = CATALOG
        .iter()
        .map(|(id, name, desc, ty, cat)| serde_json::json!({
            "id": id, "name": name, "description": desc, "type": ty, "category": cat,
            "frequency": "On demand", "format": "CSV",
            "lastGenerated": last.get(*id),
        }))
        .collect();

    Ok(HttpResponse::Ok().json(ApiResponse::success(reports, "Reports list retrieved successfully")))
}

#[utoipa::path(
    post,
    path = "/api/v1/reports/{id}/generate",
    params(("id" = String, Path, description = "Report id from GET /reports")),
    responses((status = 200, description = "CSV report", content_type = "text/csv", body = String)),
    tag = "Reports"
)]
#[post("/{id}/generate")]
pub async fn generate_report(
    pool: web::Data<PgPool>,
    user: AuthenticatedUser,
    path: web::Path<String>,
    params: Option<web::Json<GenerateParams>>,
) -> Result<HttpResponse, AppError> {
    let id = path.into_inner();
    let entry = CATALOG
        .iter()
        .find(|c| c.0 == id)
        .ok_or_else(|| AppError::NotFound(format!("Unknown report '{}'", id)))?;
    let params = params.map(|p| p.into_inner()).unwrap_or_default();
    // Reject bad input up front so it is not logged as a failed run
    parse_date(&params.start_date, "startDate")?;
    parse_date(&params.end_date, "endDate")?;

    let result = build_report(pool.get_ref(), &id, &params).await;
    let (status, rows, err) = match &result {
        Ok((_, n)) => ("Success", *n as i32, None),
        Err(e) => ("Failed", 0, Some(e.to_string())),
    };
    sqlx::query("INSERT INTO report_runs (report_id, status, row_count, generated_by, error) VALUES ($1, $2, $3, $4, $5)")
        .bind(&id)
        .bind(status)
        .bind(rows)
        .bind(&user.email)
        .bind(err)
        .execute(pool.get_ref())
        .await?;

    let (csv, _) = result?;
    let file = format!("{}-{}.csv", entry.0, Utc::now().format("%Y%m%d"));
    Ok(HttpResponse::Ok()
        .content_type("text/csv; charset=utf-8")
        .insert_header(("Content-Disposition", format!("attachment; filename=\"{}\"", file)))
        .body(csv))
}

async fn build_report(pool: &PgPool, id: &str, p: &GenerateParams) -> Result<(String, usize), AppError> {
    let start = parse_date(&p.start_date, "startDate")?;
    let end = parse_date(&p.end_date, "endDate")?;
    let status = p.status.clone().filter(|s| !s.trim().is_empty());

    let (header, rows): (Vec<&str>, Vec<Vec<String>>) = match id {
        "loan-portfolio" => {
            let rows = sqlx::query(
                r#"
                WITH sched AS (
                    SELECT loan_id, SUM(total_payment)::float8 AS scheduled,
                           COALESCE(MAX(CURRENT_DATE - due_date) FILTER (WHERE status <> 'Paid' AND due_date < CURRENT_DATE), 0) AS days_overdue
                    FROM repayment_schedules GROUP BY loan_id
                ), paid AS (SELECT loan_id, SUM(amount)::float8 AS paid FROM payments GROUP BY loan_id)
                SELECT l.id, (b.first_name || ' ' || b.last_name) AS borrower, lp.name AS product, l.status,
                       l.amount::float8 AS amount, l.interest_rate::float8 AS rate, l.tenor,
                       l.disbursement_date::date AS disbursed,
                       COALESCE(p.paid, 0) AS paid,
                       CASE WHEN l.status = 'Disbursed' THEN GREATEST(COALESCE(s.scheduled, 0) - COALESCE(p.paid, 0), 0) ELSE 0 END AS outstanding,
                       COALESCE(s.days_overdue, 0) AS days_overdue
                FROM loans l
                JOIN borrowers b ON b.id = l.borrower_id
                JOIN loan_products lp ON lp.id = l.product_id
                LEFT JOIN sched s ON s.loan_id = l.id
                LEFT JOIN paid p ON p.loan_id = l.id
                WHERE ($1::text IS NULL OR l.status = $1)
                  AND ($2::date IS NULL OR l.application_date::date >= $2)
                  AND ($3::date IS NULL OR l.application_date::date <= $3)
                ORDER BY outstanding DESC
                "#,
            )
            .bind(&status).bind(start).bind(end)
            .fetch_all(pool).await?;
            (
                vec!["Loan ID", "Borrower", "Product", "Status", "Amount", "Interest Rate", "Tenor (months)", "Disbursed", "Paid", "Outstanding", "Days Overdue"],
                rows.iter().map(|r| vec![
                    r.get::<uuid::Uuid, _>("id").to_string(),
                    r.get("borrower"), r.get("product"), r.get("status"),
                    money(r.get("amount")), money(r.get("rate")), r.get::<i32, _>("tenor").to_string(),
                    r.get::<Option<NaiveDate>, _>("disbursed").map(|d| d.to_string()).unwrap_or_default(),
                    money(r.get("paid")), money(r.get("outstanding")), r.get::<i32, _>("days_overdue").to_string(),
                ]).collect(),
            )
        }
        "repayments" => {
            let rows = sqlx::query(
                r#"
                SELECT p.payment_date::date AS date, p.loan_id, (b.first_name || ' ' || b.last_name) AS borrower,
                       p.amount::float8 AS amount, p.payment_method, COALESCE(p.reference_no, '') AS reference
                FROM payments p JOIN loans l ON l.id = p.loan_id JOIN borrowers b ON b.id = l.borrower_id
                WHERE ($1::date IS NULL OR p.payment_date::date >= $1) AND ($2::date IS NULL OR p.payment_date::date <= $2)
                ORDER BY p.payment_date DESC
                "#,
            )
            .bind(start).bind(end)
            .fetch_all(pool).await?;
            (
                vec!["Date", "Loan ID", "Borrower", "Amount", "Method", "Reference"],
                rows.iter().map(|r| vec![
                    r.get::<NaiveDate, _>("date").to_string(), r.get::<uuid::Uuid, _>("loan_id").to_string(),
                    r.get("borrower"), money(r.get("amount")), r.get("payment_method"), r.get("reference"),
                ]).collect(),
            )
        }
        "arrears" => {
            let rows = sqlx::query(
                r#"
                SELECT rs.loan_id, (b.first_name || ' ' || b.last_name) AS borrower, rs.installment_no, rs.due_date,
                       rs.total_payment::float8 AS due, (CURRENT_DATE - rs.due_date) AS days
                FROM repayment_schedules rs JOIN loans l ON l.id = rs.loan_id JOIN borrowers b ON b.id = l.borrower_id
                WHERE rs.status <> 'Paid' AND rs.due_date < CURRENT_DATE
                  AND ($1::date IS NULL OR rs.due_date >= $1) AND ($2::date IS NULL OR rs.due_date <= $2)
                ORDER BY days DESC
                "#,
            )
            .bind(start).bind(end)
            .fetch_all(pool).await?;
            (
                vec!["Loan ID", "Borrower", "Installment", "Due Date", "Amount Due", "Days Overdue"],
                rows.iter().map(|r| vec![
                    r.get::<uuid::Uuid, _>("loan_id").to_string(), r.get("borrower"),
                    r.get::<i32, _>("installment_no").to_string(), r.get::<NaiveDate, _>("due_date").to_string(),
                    money(r.get("due")), r.get::<i32, _>("days").to_string(),
                ]).collect(),
            )
        }
        "savings" => {
            let rows = sqlx::query(
                r#"
                SELECT s.account_number, (b.first_name || ' ' || b.last_name) AS customer, s.account_type,
                       s.balance::float8 AS balance, s.interest_rate::float8 AS rate, s.status, s.opened_date::date AS opened
                FROM savings_accounts s JOIN borrowers b ON b.id = s.borrower_id
                WHERE ($1::text IS NULL OR s.status = $1)
                  AND ($2::date IS NULL OR s.opened_date::date >= $2) AND ($3::date IS NULL OR s.opened_date::date <= $3)
                ORDER BY s.balance DESC
                "#,
            )
            .bind(&status).bind(start).bind(end)
            .fetch_all(pool).await?;
            (
                vec!["Account Number", "Customer", "Type", "Balance", "Interest Rate", "Status", "Opened"],
                rows.iter().map(|r| vec![
                    r.get("account_number"), r.get("customer"), r.get("account_type"),
                    money(r.get("balance")), money(r.get("rate")), r.get("status"), r.get::<NaiveDate, _>("opened").to_string(),
                ]).collect(),
            )
        }
        "expenses" => {
            let rows = sqlx::query(
                r#"
                SELECT e.date, ec.name AS category, e.description, COALESCE(e.vendor, '') AS vendor,
                       e.amount::float8 AS amount, e.status, COALESCE(e.reference, '') AS reference
                FROM expenses e JOIN expense_categories ec ON ec.id = e.category_id
                WHERE ($1::text IS NULL OR e.status = $1)
                  AND ($2::date IS NULL OR e.date >= $2) AND ($3::date IS NULL OR e.date <= $3)
                ORDER BY e.date DESC
                "#,
            )
            .bind(&status).bind(start).bind(end)
            .fetch_all(pool).await?;
            (
                vec!["Date", "Category", "Description", "Vendor", "Amount", "Status", "Reference"],
                rows.iter().map(|r| vec![
                    r.get::<NaiveDate, _>("date").to_string(), r.get("category"), r.get("description"),
                    r.get("vendor"), money(r.get("amount")), r.get("status"), r.get("reference"),
                ]).collect(),
            )
        }
        _ => return Err(AppError::NotFound(format!("Unknown report '{}'", id))),
    };

    let n = rows.len();
    Ok((to_csv(&header, rows), n))
}

#[utoipa::path(
    post,
    path = "/api/v1/reports/{id}/schedule",
    responses((status = 501, description = "Report scheduling is not available")),
    tag = "Reports"
)]
#[post("/{id}/schedule")]
pub async fn schedule_report(_path: web::Path<String>) -> HttpResponse {
    HttpResponse::NotImplemented().json(ApiResponse::<()>::error(
        "Report scheduling is not available yet; generate reports on demand instead",
    ))
}

#[utoipa::path(
    get,
    path = "/api/v1/reports/kpi",
    responses((status = 200, description = "Reporting KPIs", body = ApiResponse<serde_json::Value>)),
    tag = "Reports"
)]
#[get("/kpi")]
pub async fn get_report_kpi(pool: web::Data<PgPool>) -> Result<impl Responder, AppError> {
    let r = sqlx::query(
        "SELECT COUNT(*) FILTER (WHERE status = 'Success') AS ok, COUNT(*) FILTER (WHERE status = 'Failed') AS failed FROM report_runs",
    )
    .fetch_one(pool.get_ref())
    .await?;
    Ok(HttpResponse::Ok().json(ApiResponse::success(
        serde_json::json!({
            "totalGenerated": r.get::<i64, _>("ok"),
            "failedRuns": r.get::<i64, _>("failed"),
            "activeSchedules": 0,
            "availableReports": CATALOG.len(),
        }),
        "Reports KPI summary retrieved successfully",
    )))
}
