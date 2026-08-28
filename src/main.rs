mod builder;
mod capability;
mod crypto;
mod db;
mod static_files;

use anyhow::Context;
use axum::Router;
use axum::routing::get;
use static_files::static_handler;

const DEFAULT_DATABASE_URL: &str = "nullnet-lab.db";

async fn health() -> &'static str {
    "ok"
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let capability_report = capability::check();
    capability_report.print();
    if !capability_report.hardware_ok() {
        anyhow::bail!(
            "this machine does not meet Nullnet-Lab's minimum requirements — refusing to start"
        );
    }

    crypto::init_from_env().context("LAB_ENCRYPTION_KEY")?;

    let database_url =
        std::env::var("DATABASE_URL").unwrap_or_else(|_| DEFAULT_DATABASE_URL.to_string());
    let db = db::Db::open(&database_url).await?;
    let entries = db.entries().list().await?;
    println!(
        "nullnet-lab: database ready at {database_url} ({} entr{} known)",
        entries.len(),
        if entries.len() == 1 { "y" } else { "ies" }
    );

    let app = Router::new()
        .route("/api/health", get(health))
        .fallback(static_handler);

    let listener = tokio::net::TcpListener::bind("127.0.0.1:8085")
        .await
        .context("failed to bind 127.0.0.1:8085")?;
    println!("nullnet-lab listening on http://127.0.0.1:8085");
    axum::serve(listener, app).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use tower::ServiceExt;

    #[tokio::test]
    async fn health_returns_ok() {
        let app = Router::new().route("/api/health", get(health));
        let response = app
            .oneshot(
                Request::builder()
                    .uri("/api/health")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
    }
}
