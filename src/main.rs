use actix_web::{get, web, App, HttpResponse, HttpServer, Responder};
use lms_api::config::AppConfig;
use lms_api::db::establish_connection;
use lms_api::routes;

// Direct root health check to satisfy Render's healthCheckPath: /
#[get("/")]
async fn root_health_check() -> impl Responder {
    HttpResponse::Ok().json(serde_json::json!({ "status": "healthy", "service": "lms_api" }))
}

#[actix_web::main]
async fn main() -> std::io::Result<()> {
    // 1. Load configuration
    let config = AppConfig::from_env();

    // 2. Initialize logger
    env_logger::init_from_env(env_logger::Env::new().default_filter_or(&config.rust_log));

    // 3. Initialize database connection
    let pool = establish_connection(&config).await;

    // // Run database migrations on startup
    // println!("Running database migrations...");
    // sqlx::migrate!("./migrations")
    //     .run(&pool)
    //     .await
    //     .expect("Failed to run database migrations");
    // println!("Database migrations completed successfully.");

    // Run database migrations on startup
    println!("Running database migrations...");
    match sqlx::migrate!("./migrations").run(&pool).await {
        Ok(_) => println!("Database migrations completed successfully."),
        Err(e) => {
            eprintln!("CRITICAL: Database migrations failed: {}", e);
            // Optional: Comment out std::process::exit if you want the server 
            // to still boot up anyway so you can check logs/health pins.
            std::process::exit(1); 
        }
    }

    // Post loans disbursed/repaid before ledger posting existed (idempotent)
    match lms_api::db::ledger::backfill_loan_postings(&pool).await {
        Ok(0) => {}
        Ok(n) => println!("Posted {} existing loan(s) to the general ledger.", n),
        Err(e) => eprintln!("WARNING: loan ledger backfill failed: {:?}", e),
    }
    match lms_api::db::ledger::backfill_savings_postings(&pool).await {
        Ok(0) => {}
        Ok(n) => println!("Posted {} existing savings item(s) to the general ledger.", n),
        Err(e) => eprintln!("WARNING: savings ledger backfill failed: {:?}", e),
    }
    match lms_api::db::ledger::backfill_expense_postings(&pool).await {
        Ok(0) => {}
        Ok(n) => println!("Posted {} existing expense(s) to the general ledger.", n),
        Err(e) => eprintln!("WARNING: expense ledger backfill failed: {:?}", e),
    }
    match lms_api::db::ledger::backfill_other_income_postings(&pool).await {
        Ok(0) => {}
        Ok(n) => println!("Posted {} existing other-income record(s) to the general ledger.", n),
        Err(e) => eprintln!("WARNING: other-income ledger backfill failed: {:?}", e),
    }

    // Dynamic Port Handling: Look for Render's PORT environment variable first
    let port: u16 = std::env::var("PORT")
        .unwrap_or_else(|_| config.app_port.to_string())
        .parse()
        .expect("PORT environment variable must be a valid number");

    // Force the host to listen globally on all interfaces for production routing
    let host = std::env::var("APP_HOST")
        .unwrap_or_else(|_| "0.0.0.0".to_string());

    println!("Starting server at http://{}:{}", host, port);

    // 4. Start HttpServer
    HttpServer::new(move || {
        let cors = actix_cors::Cors::default()
            .allow_any_origin()
            .allow_any_method()
            .allow_any_header()
            .max_age(3600);

        App::new()
            .wrap(cors)
            .app_data(web::Data::new(pool.clone()))
            .app_data(web::Data::new(config.clone()))
            .service(root_health_check) // Registers public root URL http://0.0.0.0:PORT/
            .configure(routes::init)    // Registers all your regular api routes
    })
    .bind((host, port))?
    .run()
    .await
}