use actix_web::{get, post, put, delete, web, HttpResponse, Responder};
use crate::models::response::ApiResponse;
use crate::error::AppError;
use sqlx::PgPool;
use uuid::Uuid;
use serde::{Serialize, Deserialize};

#[derive(Debug, Serialize, sqlx::FromRow, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct LoanProduct {
    pub id: Uuid,
    pub name: String,
    pub description: Option<String>,
    pub r#type: String,
    pub status: String,
    pub interest_rate_min: f64,
    pub interest_rate_max: f64,
    pub processing_fee_percent: Option<f64>,
    pub insurance_percent: Option<f64>,
    pub tenor_min_months: i32,
    pub tenor_max_months: i32,
    pub min_loan_amount: f64,
    pub max_loan_amount: f64,
    pub allow_early_repayment: bool,
    pub allow_partial_repayment: bool,
    pub grace_period_months: i32,
    pub requires_collateral: bool,
    pub requires_guarantors: bool,
    pub min_guarantors: i32,
    pub min_credit_score: i32,
    pub code: Option<String>,
}

#[derive(Debug, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateProductRequest {
    pub name: String,
    pub code: Option<String>,
    pub status: Option<String>,
    pub description: Option<String>,
    pub r#type: String,
    pub interest_rate_min: f64,
    pub interest_rate_max: f64,
    pub processing_fee_percent: Option<f64>,
    pub insurance_percent: Option<f64>,
    pub tenor_min_months: i32,
    pub tenor_max_months: i32,
    pub min_loan_amount: f64,
    pub max_loan_amount: f64,
    pub allow_early_repayment: Option<bool>,
    pub allow_partial_repayment: Option<bool>,
    pub grace_period_months: Option<i32>,
    pub requires_collateral: Option<bool>,
    pub requires_guarantors: Option<bool>,
    pub min_guarantors: Option<i32>,
    pub min_credit_score: Option<i32>,
}

#[utoipa::path(
    get,
    path = "/api/v1/loan-products",
    responses(
        (status = 200, description = "List loan products", body = ApiResponse<Vec<LoanProduct>>)
    ),
    tag = "Loan Products"
)]
#[get("")]
pub async fn list_products(
    pool: web::Data<PgPool>,
) -> Result<impl Responder, AppError> {
    let products = sqlx::query_as::<_, LoanProduct>(
        r#"
        SELECT 
            id, name, description, type, status,
            interest_rate_min::float8 as interest_rate_min,
            interest_rate_max::float8 as interest_rate_max,
            processing_fee_percent::float8 as processing_fee_percent,
            insurance_percent::float8 as insurance_percent,
            tenor_min_months, tenor_max_months,
            min_loan_amount::float8 as min_loan_amount,
            max_loan_amount::float8 as max_loan_amount,
            allow_early_repayment, allow_partial_repayment,
            grace_period_months, requires_collateral, requires_guarantors,
            min_guarantors, min_credit_score, code
        FROM loan_products
        ORDER BY name ASC
        "#,
    )
    .fetch_all(pool.get_ref())
    .await?;

    Ok(HttpResponse::Ok().json(ApiResponse::success(products, "List loan products retrieved successfully")))
}

#[utoipa::path(
    post,
    path = "/api/v1/loan-products",
    responses(
        (status = 201, description = "Loan product created", body = ApiResponse<LoanProduct>)
    ),
    tag = "Loan Products"
)]
#[post("")]
pub async fn create_product(
    pool: web::Data<PgPool>,
    payload: web::Json<CreateProductRequest>,
) -> Result<impl Responder, AppError> {
    // Check if product with name already exists
    let name_exists = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT 1 FROM loan_products WHERE name = $1)"
    )
    .bind(&payload.name)
    .fetch_one(pool.get_ref())
    .await?;

    if name_exists {
        return Err(AppError::BadRequest("Loan product with this name already exists".to_string()));
    }

    let allow_early_repayment = payload.allow_early_repayment.unwrap_or(true);
    let allow_partial_repayment = payload.allow_partial_repayment.unwrap_or(true);
    let grace_period_months = payload.grace_period_months.unwrap_or(0);
    let requires_collateral = payload.requires_collateral.unwrap_or(false);
    let requires_guarantors = payload.requires_guarantors.unwrap_or(false);
    let min_guarantors = payload.min_guarantors.unwrap_or(0);
    let min_credit_score = payload.min_credit_score.unwrap_or(0);

    let product_type = crate::error::require_one_of("product type", payload.r#type.as_str(), &["Personal", "Business", "Mortgage", "Auto", "Education"])?;
    let status = match payload.status.as_deref() {
        None | Some("") => "Active".to_string(),
        Some(v) => crate::error::require_one_of("status", v, &["Active", "Inactive"])?,
    };

    let id = sqlx::query_scalar::<_, Uuid>(
        r#"
        INSERT INTO loan_products (
            name, description, type, status, interest_rate_min, interest_rate_max,
            processing_fee_percent, insurance_percent, tenor_min_months, tenor_max_months,
            min_loan_amount, max_loan_amount, allow_early_repayment, allow_partial_repayment,
            grace_period_months, requires_collateral, requires_guarantors, min_guarantors,
            min_credit_score, code
        ) VALUES (
            $1, $2, $3, $20, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, $18, $19
        ) RETURNING id
        "#
    )
    .bind(&payload.name)
    .bind(&payload.description)
    .bind(&product_type)
    .bind(payload.interest_rate_min)
    .bind(payload.interest_rate_max)
    .bind(payload.processing_fee_percent)
    .bind(payload.insurance_percent)
    .bind(payload.tenor_min_months)
    .bind(payload.tenor_max_months)
    .bind(payload.min_loan_amount)
    .bind(payload.max_loan_amount)
    .bind(allow_early_repayment)
    .bind(allow_partial_repayment)
    .bind(grace_period_months)
    .bind(requires_collateral)
    .bind(requires_guarantors)
    .bind(min_guarantors)
    .bind(min_credit_score)
    .bind(payload.code.clone().filter(|c| !c.trim().is_empty()))
    .bind(&status)
    .fetch_one(pool.get_ref())
    .await?;

    let product = sqlx::query_as::<_, LoanProduct>(
        r#"
        SELECT 
            id, name, description, type, status,
            interest_rate_min::float8 as interest_rate_min,
            interest_rate_max::float8 as interest_rate_max,
            processing_fee_percent::float8 as processing_fee_percent,
            insurance_percent::float8 as insurance_percent,
            tenor_min_months, tenor_max_months,
            min_loan_amount::float8 as min_loan_amount,
            max_loan_amount::float8 as max_loan_amount,
            allow_early_repayment, allow_partial_repayment,
            grace_period_months, requires_collateral, requires_guarantors,
            min_guarantors, min_credit_score, code
        FROM loan_products
        WHERE id = $1
        "#,
    )
    .bind(id)
    .fetch_one(pool.get_ref())
    .await?;

    Ok(HttpResponse::Created().json(ApiResponse::success(product, "Loan product created successfully")))
}

#[utoipa::path(
    get,
    path = "/api/v1/loan-products/{id}",
    params(
        ("id" = String, Path, description = "Product ID")
    ),
    responses(
        (status = 200, description = "Get product details", body = ApiResponse<LoanProduct>)
    ),
    tag = "Loan Products"
)]
#[get("/{id}")]
pub async fn get_product(
    pool: web::Data<PgPool>,
    path: web::Path<String>,
) -> Result<impl Responder, AppError> {
    let id = Uuid::parse_str(&path.into_inner())
        .map_err(|_| AppError::BadRequest("Invalid product ID format".to_string()))?;

    let product = get_product_inner(pool.get_ref(), id).await?;

    Ok(HttpResponse::Ok().json(ApiResponse::success(product, "Loan product details retrieved successfully")))
}


#[derive(Debug, Serialize, sqlx::FromRow, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProductStats {
    pub total_loans: i64,
    pub active_loans: i64,
    pub total_disbursed: f64,
    pub outstanding_balance: f64,
    /// Outstanding balance of active loans with an installment past due and not covered by payments
    pub portfolio_at_risk: f64,
    pub loans_at_risk: i64,
}

#[utoipa::path(
    get,
    path = "/api/v1/loan-products/{id}/stats",
    params(("id" = String, Path, description = "Loan product ID")),
    responses((status = 200, description = "Usage statistics for the product", body = ApiResponse<ProductStats>)),
    tag = "Loan Products"
)]
#[get("/{id}/stats")]
pub async fn get_product_stats(
    pool: web::Data<PgPool>,
    path: web::Path<String>,
) -> Result<impl Responder, AppError> {
    let id = Uuid::parse_str(&path.into_inner())
        .map_err(|_| AppError::BadRequest("Invalid product ID format".to_string()))?;
    get_product_inner(pool.get_ref(), id).await?;

    let stats = sqlx::query_as::<_, ProductStats>(
        r#"
        WITH l AS (
            SELECT l.id, l.status, l.amount,
                   COALESCE((SELECT SUM(total_payment) FROM repayment_schedules WHERE loan_id = l.id), l.amount) AS owed,
                   COALESCE((SELECT SUM(total_payment) FROM repayment_schedules
                             WHERE loan_id = l.id AND due_date < CURRENT_DATE), 0) AS due_to_date,
                   COALESCE((SELECT SUM(amount) FROM payments WHERE loan_id = l.id), 0) AS paid
            FROM loans l WHERE l.product_id = $1
        ), a AS (
            SELECT *, GREATEST(owed - paid, 0) AS outstanding FROM l
        )
        SELECT
            COUNT(*)                                                         AS total_loans,
            COUNT(*) FILTER (WHERE status = 'Disbursed')                     AS active_loans,
            COALESCE(SUM(amount) FILTER (WHERE status IN ('Disbursed','Closed')), 0)::float8 AS total_disbursed,
            COALESCE(SUM(outstanding) FILTER (WHERE status = 'Disbursed'), 0)::float8        AS outstanding_balance,
            COALESCE(SUM(outstanding) FILTER (WHERE status = 'Disbursed' AND due_to_date > paid + 0.005), 0)::float8 AS portfolio_at_risk,
            COUNT(*) FILTER (WHERE status = 'Disbursed' AND due_to_date > paid + 0.005)      AS loans_at_risk
        FROM a
        "#,
    )
    .bind(id)
    .fetch_one(pool.get_ref())
    .await?;

    Ok(HttpResponse::Ok().json(ApiResponse::success(stats, "Loan product statistics retrieved successfully")))
}

#[derive(Debug, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpdateProductRequest {
    pub name: Option<String>,
    pub code: Option<String>,
    pub description: Option<String>,
    pub r#type: Option<String>,
    pub status: Option<String>,
    pub interest_rate_min: Option<f64>,
    pub interest_rate_max: Option<f64>,
    pub processing_fee_percent: Option<f64>,
    pub insurance_percent: Option<f64>,
    pub tenor_min_months: Option<i32>,
    pub tenor_max_months: Option<i32>,
    pub min_loan_amount: Option<f64>,
    pub max_loan_amount: Option<f64>,
    pub allow_early_repayment: Option<bool>,
    pub allow_partial_repayment: Option<bool>,
    pub grace_period_months: Option<i32>,
    pub requires_collateral: Option<bool>,
    pub requires_guarantors: Option<bool>,
    pub min_guarantors: Option<i32>,
    pub min_credit_score: Option<i32>,
}

#[utoipa::path(
    put,
    path = "/api/v1/loan-products/{id}",
    params(("id" = String, Path, description = "Loan product ID")),
    request_body = UpdateProductRequest,
    responses((status = 200, description = "Loan product updated", body = ApiResponse<LoanProduct>)),
    tag = "Loan Products"
)]
#[put("/{id}")]
pub async fn update_product(
    pool: web::Data<PgPool>,
    path: web::Path<String>,
    payload: web::Json<UpdateProductRequest>,
) -> Result<impl Responder, AppError> {
    let id = Uuid::parse_str(&path.into_inner())
        .map_err(|_| AppError::BadRequest("Invalid product ID format".to_string()))?;
    let p = payload.into_inner();
    if let Some(t) = &p.r#type {
        crate::error::require_one_of("product type", t, &["Personal", "Business", "Mortgage", "Auto", "Education"])?;
    }
    if let Some(st) = &p.status {
        crate::error::require_one_of("status", st, &["Active", "Inactive"])?;
    }

    let updated = sqlx::query_scalar::<_, Uuid>(
        r#"
        UPDATE loan_products SET
            name = COALESCE($2, name),
            description = COALESCE($3, description),
            type = COALESCE($4, type),
            status = COALESCE($5, status),
            interest_rate_min = COALESCE($6, interest_rate_min),
            interest_rate_max = COALESCE($7, interest_rate_max),
            processing_fee_percent = COALESCE($8, processing_fee_percent),
            insurance_percent = COALESCE($9, insurance_percent),
            tenor_min_months = COALESCE($10, tenor_min_months),
            tenor_max_months = COALESCE($11, tenor_max_months),
            min_loan_amount = COALESCE($12, min_loan_amount),
            max_loan_amount = COALESCE($13, max_loan_amount),
            allow_early_repayment = COALESCE($14, allow_early_repayment),
            allow_partial_repayment = COALESCE($15, allow_partial_repayment),
            grace_period_months = COALESCE($16, grace_period_months),
            requires_collateral = COALESCE($17, requires_collateral),
            requires_guarantors = COALESCE($18, requires_guarantors),
            min_guarantors = COALESCE($19, min_guarantors),
            min_credit_score = COALESCE($20, min_credit_score),
            code = COALESCE($21, code),
            updated_at = NOW()
        WHERE id = $1
        RETURNING id
        "#,
    )
    .bind(id)
    .bind(p.name).bind(p.description).bind(p.r#type).bind(p.status)
    .bind(p.interest_rate_min).bind(p.interest_rate_max)
    .bind(p.processing_fee_percent).bind(p.insurance_percent)
    .bind(p.tenor_min_months).bind(p.tenor_max_months)
    .bind(p.min_loan_amount).bind(p.max_loan_amount)
    .bind(p.allow_early_repayment).bind(p.allow_partial_repayment)
    .bind(p.grace_period_months).bind(p.requires_collateral).bind(p.requires_guarantors)
    .bind(p.min_guarantors).bind(p.min_credit_score)
    .bind(p.code.filter(|c| !c.trim().is_empty()))
    .fetch_optional(pool.get_ref())
    .await?;

    if updated.is_none() {
        return Err(AppError::NotFound("Loan product not found".to_string()));
    }

    get_product_inner(pool.get_ref(), id)
        .await
        .map(|product| HttpResponse::Ok().json(ApiResponse::success(product, "Loan product updated successfully")))
}

#[utoipa::path(
    delete,
    path = "/api/v1/loan-products/{id}",
    params(("id" = String, Path, description = "Loan product ID")),
    responses(
        (status = 200, description = "Loan product deleted"),
        (status = 409, description = "Product is used by existing loans")
    ),
    tag = "Loan Products"
)]
#[delete("/{id}")]
pub async fn delete_product(
    pool: web::Data<PgPool>,
    path: web::Path<String>,
) -> Result<impl Responder, AppError> {
    let id = Uuid::parse_str(&path.into_inner())
        .map_err(|_| AppError::BadRequest("Invalid product ID format".to_string()))?;

    let in_use = sqlx::query_scalar::<_, bool>("SELECT EXISTS(SELECT 1 FROM loans WHERE product_id = $1)")
        .bind(id)
        .fetch_one(pool.get_ref())
        .await?;
    if in_use {
        return Ok(HttpResponse::Conflict().json(ApiResponse::<()>::error(
            "This product is used by existing loans and cannot be deleted. Set its status to Inactive instead.",
        )));
    }

    let result = sqlx::query("DELETE FROM loan_products WHERE id = $1")
        .bind(id)
        .execute(pool.get_ref())
        .await?;
    if result.rows_affected() == 0 {
        return Err(AppError::NotFound("Loan product not found".to_string()));
    }

    Ok(HttpResponse::Ok().json(ApiResponse::<()>::message("Loan product deleted successfully")))
}

async fn get_product_inner(pool: &PgPool, id: Uuid) -> Result<LoanProduct, AppError> {
    sqlx::query_as::<_, LoanProduct>(
        r#"
        SELECT 
            id, name, description, type, status,
            interest_rate_min::float8 as interest_rate_min,
            interest_rate_max::float8 as interest_rate_max,
            processing_fee_percent::float8 as processing_fee_percent,
            insurance_percent::float8 as insurance_percent,
            tenor_min_months, tenor_max_months,
            min_loan_amount::float8 as min_loan_amount,
            max_loan_amount::float8 as max_loan_amount,
            allow_early_repayment, allow_partial_repayment,
            grace_period_months, requires_collateral, requires_guarantors,
            min_guarantors, min_credit_score, code
        FROM loan_products
        WHERE id = $1
        "#,
    )
    .bind(id)
    .fetch_optional(pool)
    .await?
    .ok_or_else(|| AppError::NotFound("Loan product not found".to_string()))
}
