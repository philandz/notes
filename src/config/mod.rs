//! Typed config from env vars.

#[derive(Debug, Clone)]
pub struct NotesConfig {
    pub database_url: String,
    pub grpc_host: String,
    pub grpc_port: u16,
    pub http_host: String,
    pub http_port: u16,
    pub identity_grpc_url: String,
}

fn var(name: &str, default: &str) -> String {
    std::env::var(name)
        .ok()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| default.to_string())
}

impl NotesConfig {
    pub fn from_env() -> anyhow::Result<Self> {
        let database_url =
            std::env::var("DATABASE_URL").map_err(|_| anyhow::anyhow!("DATABASE_URL not set"))?;
        Ok(Self {
            database_url,
            grpc_host: var("GRPC_HOST", "127.0.0.1"),
            grpc_port: var("GRPC_PORT", "50112").parse()?,
            http_host: var("HTTP_HOST", "127.0.0.1"),
            http_port: var("HTTP_PORT", "9112").parse()?,
            identity_grpc_url: var("IDENTITY_GRPC_URL", "http://127.0.0.1:50101"),
        })
    }
}
