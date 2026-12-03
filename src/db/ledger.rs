//! Double-entry postings of loan, savings, expense and other-income activity to the general ledger.
//!
//! Loans
//! -----
//! Disbursement:  Dr 1201 Loans Receivable / Cr 1001 Cash at Bank
//! Repayment:     Dr 1001 Cash at Bank
//!                Cr 1201 Loans Receivable  (principal part)
//!                Cr 4001 Interest Income   (interest part)
//!                Cr 2105 Loan Overpayments (anything paid beyond the schedule)
//!
//! Repayments are posted as the difference between what the loan's payments
//! *should* have posted (allocated against the schedule, interest first within
//! each installment) and what is already in the ledger for that loan. Recording,
//! editing and deleting a payment therefore all go through `sync_repayments`,
//! and an edit or delete produces adjusting entries instead of rewriting history.
//!
//! Savings (one posting per savings transaction)
//! -------
//! Deposit:     Dr 1001 Cash at Bank              / Cr 2101 Customer Savings Deposits
//! Withdrawal:  Dr 2101 Customer Savings Deposits / Cr 1001 Cash at Bank
//! Interest:    Dr 5201 Interest Expense on Savings / Cr 2101
//! Fee:         Dr 2101 / Cr 4101 Savings Account Fees
//!
//! Expenses (accrual basis)
//! --------
//! Approved:    Dr 5xxx <category's expense account> / Cr 2001 Accounts Payable
//! Paid:        Dr 2001 Accounts Payable / Cr 1001 Cash at Bank
//! Like repayments, `sync_expense` posts the difference between what the
//! expense's status calls for and what is already posted, so deleting an
//! approved or paid expense produces reversing entries.
//!
//! Other income
//! ------------
//! Posted:      Dr 1001 Cash at Bank / Cr 4xxx <record's GL account>
//! Posted is final (the status endpoint refuses to move a record off it), so in
//! practice `sync_other_income` only ever posts once per record.

use crate::error::AppError;
use chrono::NaiveDate;
use sqlx::{PgPool, Postgres, Row, Transaction};
use uuid::Uuid;

pub const CASH: (&str, &str) = ("1001", "Cash at Bank");
pub const LOANS_RECEIVABLE: (&str, &str) = ("1201", "Loans Receivable");
pub const LOAN_OVERPAYMENTS: (&str, &str) = ("2105", "Loan Overpayments");
pub const INTEREST_INCOME: (&str, &str) = ("4001", "Interest Income on Loans");
pub const ACCOUNTS_PAYABLE: (&str, &str) = ("2001", "Accounts Payable");
pub const CUSTOMER_DEPOSITS: (&str, &str) = ("2101", "Customer Savings Deposits");
pub const SAVINGS_FEE_INCOME: (&str, &str) = ("4101", "Savings Account Fees");
pub const OTHER_OPERATING_EXPENSES: (&str, &str) = ("5199", "Other Operating Expenses");
pub const SAVINGS_INTEREST_EXPENSE: (&str, &str) = ("5201", "Interest Expense on Savings");

const MODULE_DISBURSE: &str = "Loan Disbursement";
const MODULE_REPAY: &str = "Loan Repayment";
const MODULE_SAVINGS: &str = "Savings";
const MODULE_EXPENSE: &str = "Expenses";
const MODULE_OTHER_INCOME: &str = "Other Income";
const EPS: f64 = 0.005;

fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

/// Loan reference shown in the ledger, matching the frontend's loan number.
pub fn loan_ref(loan_id: Uuid) -> String {
    format!("LN-{}", loan_id.to_string()[..8].to_uppercase())
}

/// What a ledger line belongs to, so it can be found again for adjustments.
#[derive(Clone, Copy)]
pub(crate) enum Link {
    Loan(Uuid),
    Savings { account: Uuid, txn: Option<Uuid> },
    Expense(Uuid),
    OtherIncome(Uuid),
}

#[allow(clippy::too_many_arguments)]
async fn insert_line(
    tx: &mut Transaction<'_, Postgres>,
    date: NaiveDate,
    account: (&str, &str),
    debit: f64,
    credit: f64,
    reference: &str,
    description: &str,
    module: &str,
    link: Link,
) -> Result<(), AppError> {
    let (mut loan_id, mut savings_account_id, mut savings_transaction_id, mut expense_id, mut other_income_id) =
        (None, None, None, None, None);
    match link {
        Link::Loan(id) => loan_id = Some(id),
        Link::Savings { account, txn } => {
            savings_account_id = Some(account);
            savings_transaction_id = txn;
        }
        Link::Expense(id) => expense_id = Some(id),
        Link::OtherIncome(id) => other_income_id = Some(id),
    }
    sqlx::query(
        r#"
        INSERT INTO general_ledger_entries
            (date, account_code, account_name, debit, credit, reference, description, module,
             loan_id, savings_account_id, savings_transaction_id, expense_id, other_income_id)
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13)
        "#,
    )
    .bind(date)
    .bind(account.0)
    .bind(account.1)
    .bind(round2(debit))
    .bind(round2(credit))
    .bind(reference)
    .bind(description)
    .bind(module)
    .bind(loan_id)
    .bind(savings_account_id)
    .bind(savings_transaction_id)
    .bind(expense_id)
    .bind(other_income_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Post a debit-side change (`delta` > 0 debits, < 0 credits the account).
#[allow(clippy::too_many_arguments)]
async fn post_debit_delta(
    tx: &mut Transaction<'_, Postgres>,
    date: NaiveDate,
    account: (&str, &str),
    delta: f64,
    reference: &str,
    description: &str,
    module: &str,
    link: Link,
) -> Result<(), AppError> {
    if delta.abs() < EPS {
        return Ok(());
    }
    let (dr, cr) = if delta > 0.0 { (delta, 0.0) } else { (0.0, -delta) };
    insert_line(tx, date, account, dr, cr, reference, description, module, link).await
}

/// Post a credit-side change (`delta` > 0 credits, < 0 debits the account).
async fn post_credit_delta(
    tx: &mut Transaction<'_, Postgres>,
    date: NaiveDate,
    account: (&str, &str),
    delta: f64,
    reference: &str,
    description: &str,
    loan_id: Uuid,
) -> Result<(), AppError> {
    if delta.abs() < EPS {
        return Ok(());
    }
    let (dr, cr) = if delta > 0.0 { (0.0, delta) } else { (-delta, 0.0) };
    insert_line(tx, date, account, dr, cr, reference, description, MODULE_REPAY, Link::Loan(loan_id)).await
}

/// Post the disbursement of a loan. Does nothing if it was already posted.
pub async fn post_disbursement(
    tx: &mut Transaction<'_, Postgres>,
    loan_id: Uuid,
    amount: f64,
    date: NaiveDate,
    borrower_name: &str,
) -> Result<(), AppError> {
    let posted: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM general_ledger_entries WHERE loan_id = $1 AND module = $2)",
    )
    .bind(loan_id)
    .bind(MODULE_DISBURSE)
    .fetch_one(&mut **tx)
    .await?;
    if posted {
        return Ok(());
    }
    let reference = loan_ref(loan_id);
    let description = format!("Loan disbursement to {}", borrower_name);
    insert_line(tx, date, LOANS_RECEIVABLE, amount, 0.0, &reference, &description, MODULE_DISBURSE, Link::Loan(loan_id)).await?;
    insert_line(tx, date, CASH, 0.0, amount, &reference, &description, MODULE_DISBURSE, Link::Loan(loan_id)).await?;
    Ok(())
}

/// Split `total_paid` into (principal, interest, overpayment) against the loan's schedule.
async fn allocate(
    tx: &mut Transaction<'_, Postgres>,
    loan_id: Uuid,
    total_paid: f64,
) -> Result<(f64, f64, f64), AppError> {
    let amount: f64 = sqlx::query_scalar("SELECT amount::float8 FROM loans WHERE id = $1")
        .bind(loan_id)
        .fetch_one(&mut **tx)
        .await?;
    let rows = sqlx::query(
        r#"SELECT interest::float8 AS interest, total_payment::float8 AS total
           FROM repayment_schedules WHERE loan_id = $1 ORDER BY installment_no"#,
    )
    .bind(loan_id)
    .fetch_all(&mut **tx)
    .await?;

    let scheduled: f64 = rows.iter().map(|r| r.get::<f64, _>("total")).sum();
    if rows.is_empty() {
        // No schedule (should not happen for a disbursed loan): treat it all as principal.
        let principal = total_paid.min(amount);
        return Ok((round2(principal), 0.0, round2(total_paid - principal)));
    }
    if total_paid + EPS >= scheduled {
        // Fully repaid: clear the receivable exactly; rounding cents go to interest.
        let interest = (scheduled - amount).max(0.0);
        return Ok((round2(amount), round2(interest), round2(total_paid - amount - interest)));
    }

    let mut remaining = total_paid;
    let mut interest = 0.0;
    for r in &rows {
        if remaining <= 0.0 {
            break;
        }
        let inst_interest: f64 = r.get("interest");
        let inst_total: f64 = r.get("total");
        let applied = remaining.min(inst_total);
        interest += applied.min(inst_interest);
        remaining -= applied;
    }
    let principal = (total_paid - interest).min(amount);
    Ok((round2(principal), round2(interest), round2(total_paid - principal - interest)))
}

/// Bring the ledger in line with the loan's payments, considering only payments
/// up to `upto_total` (pass `None` for all of them). Posts the difference.
pub async fn sync_repayments(
    tx: &mut Transaction<'_, Postgres>,
    loan_id: Uuid,
    upto_total: Option<f64>,
    date: NaiveDate,
    reference: &str,
    description: &str,
) -> Result<(), AppError> {
    let total_paid = match upto_total {
        Some(t) => t,
        None => sqlx::query_scalar("SELECT COALESCE(SUM(amount), 0)::float8 FROM payments WHERE loan_id = $1")
            .bind(loan_id)
            .fetch_one(&mut **tx)
            .await?,
    };
    let (principal, interest, overpay) = allocate(tx, loan_id, total_paid).await?;

    let posted = sqlx::query(
        r#"
        SELECT
          COALESCE(SUM(credit - debit) FILTER (WHERE account_code = $3), 0)::float8 AS principal,
          COALESCE(SUM(credit - debit) FILTER (WHERE account_code = $4), 0)::float8 AS interest,
          COALESCE(SUM(credit - debit) FILTER (WHERE account_code = $5), 0)::float8 AS overpay
        FROM general_ledger_entries WHERE loan_id = $1 AND module = $2
        "#,
    )
    .bind(loan_id)
    .bind(MODULE_REPAY)
    .bind(LOANS_RECEIVABLE.0)
    .bind(INTEREST_INCOME.0)
    .bind(LOAN_OVERPAYMENTS.0)
    .fetch_one(&mut **tx)
    .await?;

    let d_principal = round2(principal - posted.get::<f64, _>("principal"));
    let d_interest = round2(interest - posted.get::<f64, _>("interest"));
    let d_overpay = round2(overpay - posted.get::<f64, _>("overpay"));
    let d_cash = round2(d_principal + d_interest + d_overpay);
    if d_principal.abs() < EPS && d_interest.abs() < EPS && d_overpay.abs() < EPS {
        return Ok(());
    }

    // Cash moves opposite to the credits
    if d_cash.abs() >= EPS {
        let (dr, cr) = if d_cash > 0.0 { (d_cash, 0.0) } else { (0.0, -d_cash) };
        insert_line(tx, date, CASH, dr, cr, reference, description, MODULE_REPAY, Link::Loan(loan_id)).await?;
    }
    post_credit_delta(tx, date, LOANS_RECEIVABLE, d_principal, reference, description, loan_id).await?;
    post_credit_delta(tx, date, INTEREST_INCOME, d_interest, reference, description, loan_id).await?;
    post_credit_delta(tx, date, LOAN_OVERPAYMENTS, d_overpay, reference, description, loan_id).await?;
    Ok(())
}

/// Post loans that were disbursed or repaid before ledger posting existed.
/// Idempotent: loans whose disbursement is already in the ledger are skipped.
pub async fn backfill_loan_postings(pool: &PgPool) -> Result<usize, AppError> {
    let loans = sqlx::query(
        r#"
        SELECT l.id, l.amount::float8 AS amount,
               COALESCE(l.disbursement_date, l.updated_at)::date AS disbursed_on,
               b.first_name || ' ' || b.last_name AS borrower
        FROM loans l JOIN borrowers b ON b.id = l.borrower_id
        WHERE l.status IN ('Disbursed', 'Closed')
          AND NOT EXISTS (SELECT 1 FROM general_ledger_entries g
                          WHERE g.loan_id = l.id AND g.module = $1)
        "#,
    )
    .bind(MODULE_DISBURSE)
    .fetch_all(pool)
    .await?;

    for loan in &loans {
        let loan_id: Uuid = loan.get("id");
        let mut tx = pool.begin().await?;
        post_disbursement(&mut tx, loan_id, loan.get("amount"), loan.get("disbursed_on"), &loan.get::<String, _>("borrower")).await?;

        // Replay the payments in order so each gets its own posting
        let payments = sqlx::query(
            "SELECT amount::float8 AS amount, payment_date::date AS paid_on, reference_no FROM payments WHERE loan_id = $1 ORDER BY payment_date, created_at",
        )
        .bind(loan_id)
        .fetch_all(&mut *tx)
        .await?;
        let mut running = 0.0;
        for p in &payments {
            running += p.get::<f64, _>("amount");
            let reference: Option<String> = p.get("reference_no");
            let reference = reference.unwrap_or_else(|| loan_ref(loan_id));
            sync_repayments(&mut tx, loan_id, Some(running), p.get("paid_on"), &reference,
                &format!("Repayment on {} (backfilled)", loan_ref(loan_id))).await?;
        }
        tx.commit().await?;
    }
    Ok(loans.len())
}


// ---------------------------------------------------------------------------
// Savings
// ---------------------------------------------------------------------------

/// Post one savings transaction (Deposit, Withdrawal, Interest or Fee).
#[allow(clippy::too_many_arguments)]
pub async fn post_savings_transaction(
    tx: &mut Transaction<'_, Postgres>,
    account_id: Uuid,
    txn_id: Uuid,
    kind: &str,
    amount: f64,
    date: NaiveDate,
    reference: &str,
    description: &str,
) -> Result<(), AppError> {
    let (debit, credit) = match kind {
        "Deposit" => (CASH, CUSTOMER_DEPOSITS),
        "Withdrawal" => (CUSTOMER_DEPOSITS, CASH),
        "Interest" => (SAVINGS_INTEREST_EXPENSE, CUSTOMER_DEPOSITS),
        "Fee" => (CUSTOMER_DEPOSITS, SAVINGS_FEE_INCOME),
        other => return Err(AppError::BadRequest(format!("Unsupported savings transaction type '{}'", other))),
    };
    let link = Link::Savings { account: account_id, txn: Some(txn_id) };
    insert_line(tx, date, debit, amount, 0.0, reference, description, MODULE_SAVINGS, link).await?;
    insert_line(tx, date, credit, 0.0, amount, reference, description, MODULE_SAVINGS, link).await?;
    Ok(())
}

/// Post savings transactions made before ledger posting existed, then post an
/// opening-balance entry for any account whose balance still differs from its
/// deposits in the ledger (e.g. balances that were loaded without transactions).
/// Idempotent: posted transactions are skipped and balanced accounts left alone.
pub async fn backfill_savings_postings(pool: &PgPool) -> Result<usize, AppError> {
    let mut tx = pool.begin().await?;
    let txns = sqlx::query(
        r#"
        SELECT t.id, t.account_id, t.type, t.amount::float8 AS amount,
               t.transaction_date::date AS txn_date, t.reference, sa.account_number
        FROM savings_transactions t JOIN savings_accounts sa ON sa.id = t.account_id
        WHERE NOT EXISTS (SELECT 1 FROM general_ledger_entries g WHERE g.savings_transaction_id = t.id)
        ORDER BY t.transaction_date
        "#,
    )
    .fetch_all(&mut *tx)
    .await?;
    for t in &txns {
        let kind: String = t.get("type");
        let account_number: String = t.get("account_number");
        post_savings_transaction(&mut tx, t.get("account_id"), t.get("id"), &kind, t.get("amount"),
            t.get("txn_date"), &t.get::<String, _>("reference"),
            &format!("{} on {} (backfilled)", kind, account_number)).await?;
    }

    let unbalanced = sqlx::query(
        r#"
        SELECT sa.id, sa.account_number, sa.opened_date::date AS opened_on,
               (sa.balance - COALESCE((SELECT SUM(g.credit - g.debit) FROM general_ledger_entries g
                                       WHERE g.savings_account_id = sa.id AND g.account_code = $1), 0))::float8 AS diff
        FROM savings_accounts sa
        "#,
    )
    .bind(CUSTOMER_DEPOSITS.0)
    .fetch_all(&mut *tx)
    .await?;
    let mut adjusted = 0;
    for a in &unbalanced {
        let diff = round2(a.get::<f64, _>("diff"));
        if diff.abs() < EPS {
            continue;
        }
        let account_number: String = a.get("account_number");
        let link = Link::Savings { account: a.get("id"), txn: None };
        let reference = format!("OB-{}", account_number);
        let description = format!("Opening balance for {} (backfilled)", account_number);
        let date: NaiveDate = a.get("opened_on");
        post_debit_delta(&mut tx, date, CASH, diff, &reference, &description, MODULE_SAVINGS, link).await?;
        post_debit_delta(&mut tx, date, CUSTOMER_DEPOSITS, -diff, &reference, &description, MODULE_SAVINGS, link).await?;
        adjusted += 1;
    }
    tx.commit().await?;
    Ok(txns.len() + adjusted)
}

// ---------------------------------------------------------------------------
// Expenses
// ---------------------------------------------------------------------------

/// Bring the ledger in line with an expense's status: accrued once Approved,
/// paid once Paid, fully reversed when `deleted`. Call it before deleting the
/// expense row. `today` dates payments and reversals; accruals use the expense
/// date. Returns whether anything was posted.
pub async fn sync_expense(
    tx: &mut Transaction<'_, Postgres>,
    expense_id: Uuid,
    deleted: bool,
    today: NaiveDate,
) -> Result<bool, AppError> {
    let Some(e) = sqlx::query(
        r#"
        SELECT e.amount::float8 AS amount, e.status, e.date, e.description, e.reference,
               ec.name AS category, ec.gl_account_code
        FROM expenses e JOIN expense_categories ec ON ec.id = e.category_id
        WHERE e.id = $1
        "#,
    )
    .bind(expense_id)
    .fetch_optional(&mut **tx)
    .await?
    else {
        return Ok(false);
    };

    let amount: f64 = e.get("amount");
    let status: String = e.get("status");
    let (accrued, paid) = match (deleted, status.as_str()) {
        (false, "Approved") => (amount, 0.0),
        (false, "Paid") => (amount, amount),
        _ => (0.0, 0.0),
    };

    let posted = sqlx::query(
        r#"
        SELECT
          COALESCE(SUM(debit - credit) FILTER (WHERE account_code LIKE '5%'), 0)::float8 AS accrued,
          COALESCE(SUM(credit - debit) FILTER (WHERE account_code = $2), 0)::float8 AS paid
        FROM general_ledger_entries WHERE expense_id = $1
        "#,
    )
    .bind(expense_id)
    .bind(CASH.0)
    .fetch_one(&mut **tx)
    .await?;
    let d_accrued = round2(accrued - posted.get::<f64, _>("accrued"));
    let d_paid = round2(paid - posted.get::<f64, _>("paid"));
    if d_accrued.abs() < EPS && d_paid.abs() < EPS {
        return Ok(false);
    }

    let category: String = e.get("category");
    let gl_code: Option<String> = e.get("gl_account_code");
    let expense_account = match gl_code.as_deref() {
        Some(code) if !code.trim().is_empty() => (code, category.as_str()),
        _ => OTHER_OPERATING_EXPENSES,
    };
    let description: String = e.get("description");
    let reference: Option<String> = e.get("reference");
    let reference = reference
        .filter(|r| !r.trim().is_empty())
        .unwrap_or_else(|| format!("EXP-{}", expense_id.to_string()[..8].to_uppercase()));
    let link = Link::Expense(expense_id);

    if d_accrued.abs() >= EPS {
        let (date, r, desc) = if d_accrued > 0.0 {
            (e.get::<NaiveDate, _>("date"), reference.clone(), format!("{}: {}", category, description))
        } else {
            (today, format!("REV-{}", reference), format!("Reversal (expense deleted): {}", description))
        };
        post_debit_delta(tx, date, expense_account, d_accrued, &r, &desc, MODULE_EXPENSE, link).await?;
        post_debit_delta(tx, date, ACCOUNTS_PAYABLE, -d_accrued, &r, &desc, MODULE_EXPENSE, link).await?;
    }
    if d_paid.abs() >= EPS {
        let (r, desc) = if d_paid > 0.0 {
            (reference.clone(), format!("Payment: {}", description))
        } else {
            (format!("REV-{}", reference), format!("Reversal of payment (expense deleted): {}", description))
        };
        post_debit_delta(tx, today, ACCOUNTS_PAYABLE, d_paid, &r, &desc, MODULE_EXPENSE, link).await?;
        post_debit_delta(tx, today, CASH, -d_paid, &r, &desc, MODULE_EXPENSE, link).await?;
    }
    Ok(true)
}

/// Post approved/paid expenses recorded before ledger posting existed. Idempotent.
pub async fn backfill_expense_postings(pool: &PgPool) -> Result<usize, AppError> {
    let expenses = sqlx::query(
        "SELECT id, updated_at::date AS changed_on FROM expenses WHERE status IN ('Approved', 'Paid') ORDER BY date, created_at",
    )
    .fetch_all(pool)
    .await?;
    let mut tx = pool.begin().await?;
    let mut posted = 0;
    for e in &expenses {
        if sync_expense(&mut tx, e.get("id"), false, e.get("changed_on")).await? {
            posted += 1;
        }
    }
    tx.commit().await?;
    Ok(posted)
}


// ---------------------------------------------------------------------------
// Other income
// ---------------------------------------------------------------------------

/// The income account an other-income record may be posted to, with its name.
/// Loan interest (4001) is reserved for repayments.
pub fn other_income_account(code: &str) -> Result<(&str, &'static str), AppError> {
    let name = match code {
        "4010" => "Processing Fees",
        "4020" => "Late Payment Fees",
        "4030" => "Penalties",
        "4040" => "Interest Income",
        "4050" => "Service Charges",
        c if c == INTEREST_INCOME.0 => {
            return Err(AppError::BadRequest(
                "GL account 4001 is reserved for loan interest posted by repayments".to_string(),
            ))
        }
        c if c.len() == 4 && c.starts_with('4') && c.chars().all(|ch| ch.is_ascii_digit()) => "Other Income",
        _ => {
            return Err(AppError::BadRequest(format!(
                "GL account '{}' is not an income account (expected a 4xxx code)",
                code
            )))
        }
    };
    Ok((code, name))
}

/// Bring the ledger in line with an other-income record: Dr Cash / Cr its
/// income account while Posted. Would reverse a record moved off Posted, though
/// the status endpoint forbids that. `today` dates reversals; postings use the record's date. Returns whether anything was posted.
pub async fn sync_other_income(
    tx: &mut Transaction<'_, Postgres>,
    income_id: Uuid,
    today: NaiveDate,
) -> Result<bool, AppError> {
    let Some(r) = sqlx::query(
        "SELECT amount::float8 AS amount, status, date, gl_account, reference, category, description FROM other_incomes WHERE id = $1",
    )
    .bind(income_id)
    .fetch_optional(&mut **tx)
    .await?
    else {
        return Ok(false);
    };

    let target = if r.get::<String, _>("status") == "Posted" { r.get::<f64, _>("amount") } else { 0.0 };
    // Income lines only (not cash); old one-sided entries and their corrections net to zero here
    let posted: f64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(credit - debit), 0)::float8 FROM general_ledger_entries WHERE other_income_id = $1 AND account_code <> $2",
    )
    .bind(income_id)
    .bind(CASH.0)
    .fetch_one(&mut **tx)
    .await?;
    let delta = round2(target - posted);
    if delta.abs() < EPS {
        return Ok(false);
    }

    let gl_account: String = r.get("gl_account");
    let account = other_income_account(gl_account.trim())?;
    let reference: String = r.get("reference");
    let description: String = r.get("description");
    let category: String = r.get("category");
    let (date, reference, description) = if delta > 0.0 {
        (r.get::<NaiveDate, _>("date"), reference, format!("{}: {}", category, description))
    } else {
        (today, format!("REV-{}", reference), format!("Reversal (unposted): {}", description))
    };
    let link = Link::OtherIncome(income_id);
    post_debit_delta(tx, date, CASH, delta, &reference, &description, MODULE_OTHER_INCOME, link).await?;
    post_debit_delta(tx, date, account, -delta, &reference, &description, MODULE_OTHER_INCOME, link).await?;
    Ok(true)
}

/// Post Posted other-income records that are not (correctly) in the ledger. Idempotent.
pub async fn backfill_other_income_postings(pool: &PgPool) -> Result<usize, AppError> {
    let ids: Vec<(Uuid, NaiveDate)> = sqlx::query_as("SELECT id, updated_at::date FROM other_incomes ORDER BY date, created_at")
        .fetch_all(pool)
        .await?;
    let mut tx = pool.begin().await?;
    let mut posted = 0;
    for (id, changed_on) in ids {
        // A record with an invalid GL account is rejected before anything is
        // written, so it can be skipped without spoiling the transaction.
        match sync_other_income(&mut tx, id, changed_on).await {
            Ok(true) => posted += 1,
            Ok(false) => {}
            Err(AppError::BadRequest(msg)) => eprintln!("WARNING: other income {} not posted: {}", id, msg),
            Err(e) => return Err(e),
        }
    }
    tx.commit().await?;
    Ok(posted)
}
