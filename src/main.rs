mod static_files;

use axum::Router;
use axum::routing::get;
use static_files::static_handler;

async fn health() -> &'static str {
    "ok"
}

#[tokio::main]
async fn main() {
    let app = Router::new()
        .route("/api/health", get(health))
        .fallback(static_handler);

    let listener = tokio::net::TcpListener::bind("127.0.0.1:8085")
        .await
        .expect("failed to bind 127.0.0.1:8085");
    println!("nullnet-lab listening on http://127.0.0.1:8085");
    axum::serve(listener, app).await.expect("server error");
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
