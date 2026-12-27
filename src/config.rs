//! Typed runtime configuration.
//!
//! [`Config::from_env`] fails fast: a misconfigured function instance should
//! refuse to start (the Vercel entry point then serves a degraded
//! health/docs-only router) rather than fail obscurely per request.

use std::fmt;
use std::str::FromStr;

/// Errors returned while building [`Config`].
#[derive(Debug)]
pub enum ConfigError {
    Missing(&'static str),
    Invalid(String),
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ConfigError::Missing(key) => write!(f, "{key} must be set"),
            ConfigError::Invalid(message) => write!(f, "invalid configuration: {message}"),
        }
    }
}

impl std::error::Error for ConfigError {}

/// Runtime configuration for one function instance / process.
#[derive(Debug, Clone)]
pub struct Config {
    /// Pooled Postgres URL (Neon `-pooler` / Supabase pooler / local compose).
    pub database_url: String,
    /// HS256 signing secret for access tokens. At least 32 characters.
    pub jwt_secret: String,
    /// Exact browser origins allowed by CORS. Wildcards are rejected.
    pub cors_allowed_origins: Vec<String>,
    /// Access-token lifetime in seconds (15 minutes by default).
    pub access_token_ttl_secs: i64,
    /// Refresh-token lifetime in seconds (30 days by default).
    pub refresh_token_ttl_secs: i64,
    /// Hard request body size limit in bytes.
    pub max_body_bytes: usize,
    /// Per-request timeout applied by the timeout middleware.
    pub request_timeout_secs: u64,
    /// Max login attempts per rate-limit window, per (IP, email) key.
    pub login_rate_limit: i64,
    /// Max register attempts per rate-limit window, per IP key.
    pub register_rate_limit: i64,
    /// Fixed-window length for the Postgres rate limiter, in seconds.
    pub rate_limit_window_secs: i64,
    /// Small pool: on serverless each instance holds its own pool.
    pub pool_max_connections: u32,
}

impl Config {
    /// Build configuration from environment variables, failing fast.
    pub fn from_env() -> Result<Self, ConfigError> {
        let database_url = required("DATABASE_URL")?;
        let jwt_secret = required("JWT_SECRET")?;
        check_jwt_secret(&jwt_secret)?;

        let cors_allowed_origins = env_or(
            "CORS_ALLOWED_ORIGINS",
            "http://localhost:3000,http://localhost:5173",
        )
        .split(',')
        .map(|origin| origin.trim().to_owned())
        .filter(|origin| !origin.is_empty())
        .collect::<Vec<_>>();
        if cors_allowed_origins.is_empty() {
            return Err(ConfigError::Invalid(
                "CORS_ALLOWED_ORIGINS must list at least one origin".into(),
            ));
        }
        for origin in &cors_allowed_origins {
            if origin == "*" {
                return Err(ConfigError::Invalid(
                    "CORS_ALLOWED_ORIGINS must not contain a wildcard".into(),
                ));
            }
            if !(origin.starts_with("http://") || origin.starts_with("https://")) {
                return Err(ConfigError::Invalid(format!(
                    "CORS origin {origin:?} must start with http:// or https://"
                )));
            }
        }

        let config = Config {
            database_url: database_url.trim().to_owned(),
            jwt_secret,
            cors_allowed_origins,
            access_token_ttl_secs: env_parse("ACCESS_TOKEN_TTL_SECS", 900)?,
            refresh_token_ttl_secs: env_parse("REFRESH_TOKEN_TTL_SECS", 2_592_000)?,
            max_body_bytes: env_parse("MAX_BODY_BYTES", 65_536_usize)?,
            request_timeout_secs: env_parse("REQUEST_TIMEOUT_SECS", 30_u64)?,
            login_rate_limit: env_parse("LOGIN_RATE_LIMIT", 10)?,
            register_rate_limit: env_parse("REGISTER_RATE_LIMIT", 5)?,
            rate_limit_window_secs: env_parse("RATE_LIMIT_WINDOW_SECS", 60)?,
            pool_max_connections: env_parse("DATABASE_POOL_MAX_CONNECTIONS", 5_u32)?,
        };
        config.validate()?;
        Ok(config)
    }

    /// Production defaults for `database_url`; tests override fields after.
    pub fn with_defaults(database_url: String) -> Self {
        Config {
            database_url,
            jwt_secret: "test-secret-with-at-least-32-characters".to_owned(),
            cors_allowed_origins: vec!["http://localhost:3000".to_owned()],
            access_token_ttl_secs: 900,
            refresh_token_ttl_secs: 2_592_000,
            max_body_bytes: 65_536,
            request_timeout_secs: 30,
            login_rate_limit: 10,
            register_rate_limit: 5,
            rate_limit_window_secs: 60,
            pool_max_connections: 5,
        }
    }

    fn validate(&self) -> Result<(), ConfigError> {
        check_jwt_secret(&self.jwt_secret)?;
        if self.database_url.trim().is_empty() {
            return Err(ConfigError::Invalid(
                "DATABASE_URL must not be empty".into(),
            ));
        }
        if self.access_token_ttl_secs <= 0 || self.refresh_token_ttl_secs <= 0 {
            return Err(ConfigError::Invalid("token TTLs must be positive".into()));
        }
        if self.max_body_bytes == 0 {
            return Err(ConfigError::Invalid(
                "MAX_BODY_BYTES must be positive".into(),
            ));
        }
        if self.request_timeout_secs == 0 {
            return Err(ConfigError::Invalid(
                "REQUEST_TIMEOUT_SECS must be positive".into(),
            ));
        }
        if self.login_rate_limit <= 0 || self.register_rate_limit <= 0 {
            return Err(ConfigError::Invalid("rate limits must be positive".into()));
        }
        if self.rate_limit_window_secs <= 0 {
            return Err(ConfigError::Invalid(
                "RATE_LIMIT_WINDOW_SECS must be positive".into(),
            ));
        }
        if !(1..=50).contains(&self.pool_max_connections) {
            return Err(ConfigError::Invalid(
                "DATABASE_POOL_MAX_CONNECTIONS must be between 1 and 50".into(),
            ));
        }
        Ok(())
    }
}

fn check_jwt_secret(secret: &str) -> Result<(), ConfigError> {
    if secret.len() < 32 {
        return Err(ConfigError::Invalid(
            "JWT_SECRET must be at least 32 characters".into(),
        ));
    }
    Ok(())
}

fn required(key: &'static str) -> Result<String, ConfigError> {
    match std::env::var(key) {
        Ok(value) if !value.trim().is_empty() => Ok(value),
        _ => Err(ConfigError::Missing(key)),
    }
}

fn env_or(key: &str, default: &str) -> String {
    match std::env::var(key) {
        Ok(value) if !value.trim().is_empty() => value,
        _ => default.to_owned(),
    }
}

fn env_parse<T>(key: &'static str, default: T) -> Result<T, ConfigError>
where
    T: FromStr,
    T::Err: fmt::Display,
{
    match std::env::var(key) {
        Ok(value) if !value.trim().is_empty() => value
            .trim()
            .parse::<T>()
            .map_err(|err| ConfigError::Invalid(format!("{key} must be a valid number: {err}"))),
        _ => Ok(default),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jwt_secret_length_is_enforced() {
        assert!(check_jwt_secret("short").is_err());
        assert!(check_jwt_secret("a".repeat(32).as_str()).is_ok());
    }

    #[test]
    fn defaults_match_the_security_spec() {
        let config = Config::with_defaults("postgres://example/db".into());
        assert_eq!(config.access_token_ttl_secs, 900);
        assert_eq!(config.refresh_token_ttl_secs, 30 * 24 * 60 * 60);
        assert!(config.validate().is_ok());
    }

    #[test]
    fn validate_rejects_zero_rate_limit() {
        let mut config = Config::with_defaults("postgres://example/db".into());
        config.login_rate_limit = 0;
        assert!(config.validate().is_err());
    }
}
