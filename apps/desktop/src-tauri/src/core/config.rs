use std::env;

#[derive(Debug, Clone)]
pub struct AppConfig {
    pub version: String,
    pub environment: String,
}

impl AppConfig {
    /// Loads application configuration from environment variables with safe defaults.
    pub fn from_env() -> Self {
        let environment = env::var("NODE_ENV").unwrap_or_else(|_| "development".to_string());
        Self {
            version: env!("CARGO_PKG_VERSION").to_string(),
            environment,
        }
    }
}
