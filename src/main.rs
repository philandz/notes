use std::{net::SocketAddr, sync::Arc};

use axum::{routing::get, Json, Router};
use notes::config::NotesConfig;
use notes::handler::NotesHandler;
use notes::manager::biz::NotesBiz;
use notes::manager::client::IdentityClient;
use notes::manager::repository::NotesRepository;
use notes::pb::service::notes::notes_service_server::NotesServiceServer;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    dotenvy::dotenv().ok();
    let rust_log = std::env::var("RUST_LOG").ok();
    philand_logging::init("notes", rust_log.as_deref().or(Some("notes=debug")));
    let app_info = philand_application::from_env_with_prefix("NOTES_APP");
    tracing::info!("starting {}", app_info.user_agent());

    let config = NotesConfig::from_env()?;
    let repo = NotesRepository::new(&config.database_url)
        .await
        .map_err(|e| anyhow::anyhow!("Failed to init repository: {e}"))?;
    let identity = Arc::new(IdentityClient::connect_lazy(&config.identity_grpc_url)?);
    let biz = Arc::new(NotesBiz::new(repo, identity));

    let grpc_addr: SocketAddr = format!("{}:{}", config.grpc_host, config.grpc_port).parse()?;
    let grpc_server = tonic::transport::Server::builder()
        .add_service(NotesServiceServer::new(NotesHandler::new(biz)))
        .serve(grpc_addr);
    tracing::info!("gRPC server listening on {}", grpc_addr);

    let http_addr: SocketAddr = format!("{}:{}", config.http_host, config.http_port).parse()?;
    let http_app = Router::new().route("/health", get(health_check));
    let http_listener = tokio::net::TcpListener::bind(http_addr).await?;
    tracing::info!("HTTP server listening on {}", http_addr);

    tokio::select! {
        res = grpc_server => { if let Err(e) = res { tracing::error!("gRPC error: {}", e); } }
        res = axum::serve(http_listener, http_app) => { if let Err(e) = res { tracing::error!("HTTP error: {}", e); } }
    }
    Ok(())
}

async fn health_check() -> Json<serde_json::Value> {
    Json(serde_json::json!({ "status": "ok", "service": "notes" }))
}
