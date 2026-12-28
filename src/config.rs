//! Environment settings validated before the server starts.

use std::{env, net::SocketAddr};

use sqlx::postgres::PgConnectOptions;
use thiserror::Error;
use url::{Host, Url};

const DEFAULT_BIND_ADDR: SocketAddr =
    SocketAddr::new(std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST), 3000);
pub(crate) const DEFAULT_HASH_CONCURRENCY: usize = 2;

/// Determines whether server startup may manage the database schema.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Environment {
    Development,
    Production,
}

/// Validated process settings.
pub struct Config {
    pub(crate) database: PgConnectOptions,
    pub(crate) bind_addr: SocketAddr,
    pub(crate) environment: Environment,
    pub(crate) origin: String,
    cookie_secure: bool,
    pub(crate) hash_concurrency: usize,
}

/// Invalid or missing startup settings.
#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("DATABASE_URL is required")]
    MissingDatabaseUrl,
    #[error("DATABASE_URL must be a valid PostgreSQL URL")]
    InvalidDatabaseUrl,
    #[error("BIND_ADDR must be a valid IP address and port")]
    InvalidBindAddr,
    #[error("APP_ENV must be development or production")]
    InvalidAppEnvironment,
    #[error("APP_ORIGIN is required")]
    MissingOrigin,
    #[error("APP_ORIGIN must be a canonical HTTP or HTTPS origin")]
    InvalidOrigin,
    #[error("COOKIE_SECURE must be true or false")]
    InvalidCookieSecure,
    #[error("HASH_CONCURRENCY must be an integer from 1 to 32")]
    InvalidHashConcurrency,
    #[error("HTTP origins and insecure cookies require development mode and a loopback origin")]
    InsecureSettings,
}

impl Config {
    /// Read and validate process settings.
    ///
    /// # Errors
    ///
    /// Returns a settings error when a required value is missing or a supplied value is invalid.
    pub fn from_env() -> Result<Self, ConfigError> {
        let database = database_from_env()?;
        let bind_addr = optional_env("BIND_ADDR", ConfigError::InvalidBindAddr)?;
        let environment = optional_env("APP_ENV", ConfigError::InvalidAppEnvironment)?;
        let origin = optional_env("APP_ORIGIN", ConfigError::InvalidOrigin)?;
        let cookie_secure = optional_env("COOKIE_SECURE", ConfigError::InvalidCookieSecure)?;
        let hash_concurrency =
            optional_env("HASH_CONCURRENCY", ConfigError::InvalidHashConcurrency)?;
        Self::parse(
            database,
            bind_addr.as_deref(),
            environment.as_deref(),
            origin.as_deref(),
            cookie_secure.as_deref(),
            hash_concurrency.as_deref(),
        )
    }

    /// Return the origin browsers must send on state-changing requests.
    pub fn origin(&self) -> &str {
        &self.origin
    }

    /// Return whether session cookies require HTTPS.
    pub fn cookie_secure(&self) -> bool {
        self.cookie_secure
    }

    fn parse(
        database: PgConnectOptions,
        bind_addr: Option<&str>,
        environment: Option<&str>,
        origin: Option<&str>,
        cookie_secure: Option<&str>,
        hash_concurrency: Option<&str>,
    ) -> Result<Self, ConfigError> {
        let bind_addr = match bind_addr {
            Some(value) => value.parse().map_err(|_| ConfigError::InvalidBindAddr)?,
            None => DEFAULT_BIND_ADDR,
        };
        let environment = match environment {
            Some("development") => Environment::Development,
            None | Some("production") => Environment::Production,
            Some(_) => return Err(ConfigError::InvalidAppEnvironment),
        };
        let cookie_secure = match cookie_secure {
            None | Some("true") => true,
            Some("false") => false,
            Some(_) => return Err(ConfigError::InvalidCookieSecure),
        };
        let origin = origin.ok_or(ConfigError::MissingOrigin)?;
        let parsed_origin = Url::parse(origin).map_err(|_| ConfigError::InvalidOrigin)?;
        if !matches!(parsed_origin.scheme(), "http" | "https")
            || parsed_origin.origin().ascii_serialization() != origin
        {
            return Err(ConfigError::InvalidOrigin);
        }
        if parsed_origin.scheme() == "http" || !cookie_secure {
            let loopback_origin = match parsed_origin.host() {
                Some(Host::Domain(domain)) => domain == "localhost",
                Some(Host::Ipv4(ip)) => ip.is_loopback(),
                Some(Host::Ipv6(ip)) => ip.is_loopback(),
                None => false,
            };
            if environment != Environment::Development || !loopback_origin {
                return Err(ConfigError::InsecureSettings);
            }
        }
        Ok(Self {
            database,
            bind_addr,
            environment,
            origin: origin.to_owned(),
            cookie_secure,
            hash_concurrency: parse_hash_concurrency(hash_concurrency)?,
        })
    }
}

fn parse_hash_concurrency(value: Option<&str>) -> Result<usize, ConfigError> {
    match value {
        None => Ok(DEFAULT_HASH_CONCURRENCY),
        Some(value) => value
            .parse::<usize>()
            .ok()
            .filter(|limit| (1..=32).contains(limit))
            .ok_or(ConfigError::InvalidHashConcurrency),
    }
}

pub(crate) fn database_from_env() -> Result<PgConnectOptions, ConfigError> {
    let value = optional_env("DATABASE_URL", ConfigError::InvalidDatabaseUrl)?
        .ok_or(ConfigError::MissingDatabaseUrl)?;
    parse_database(&value)
}

fn optional_env(name: &str, invalid: ConfigError) -> Result<Option<String>, ConfigError> {
    match env::var(name) {
        Ok(value) => Ok(Some(value)),
        Err(env::VarError::NotPresent) => Ok(None),
        Err(env::VarError::NotUnicode(_)) => Err(invalid),
    }
}

fn parse_database(value: &str) -> Result<PgConnectOptions, ConfigError> {
    if value.is_empty() {
        return Err(ConfigError::MissingDatabaseUrl);
    }
    if !value.starts_with("postgres://") && !value.starts_with("postgresql://") {
        return Err(ConfigError::InvalidDatabaseUrl);
    }
    value.parse().map_err(|_| ConfigError::InvalidDatabaseUrl)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(
        bind_addr: Option<&str>,
        environment: Option<&str>,
        origin: Option<&str>,
        cookie_secure: Option<&str>,
    ) -> Result<Config, ConfigError> {
        Config::parse(
            parse_database("postgres://localhost/latch_dev")?,
            bind_addr,
            environment,
            origin,
            cookie_secure,
            None,
        )
    }

    #[test]
    fn validates_hash_concurrency_bounds() -> Result<(), ConfigError> {
        assert_eq!(parse_hash_concurrency(None)?, 2);
        assert_eq!(parse_hash_concurrency(Some("1"))?, 1);
        assert_eq!(parse_hash_concurrency(Some("32"))?, 32);
        for value in ["0", "33", "-1", "auto", ""] {
            assert!(matches!(
                parse_hash_concurrency(Some(value)),
                Err(ConfigError::InvalidHashConcurrency)
            ));
        }
        Ok(())
    }

    #[test]
    fn defaults_to_ipv4_loopback_with_production_and_secure_cookies() -> Result<(), ConfigError> {
        let config = parse(None, None, Some("https://app.example.test"), None)?;
        assert_eq!(config.bind_addr, SocketAddr::from(([127, 0, 0, 1], 3000)));
        assert_eq!(config.environment, Environment::Production);
        assert_eq!(config.origin(), "https://app.example.test");
        assert!(config.cookie_secure());
        Ok(())
    }

    #[test]
    fn supports_explicit_local_http_development() -> Result<(), ConfigError> {
        for origin in [
            "http://localhost:4444",
            "http://127.0.0.1:4444",
            "http://[::1]:4444",
        ] {
            let config = parse(
                Some("[::1]:4444"),
                Some("development"),
                Some(origin),
                Some("false"),
            )?;
            assert_eq!(
                config.bind_addr,
                "[::1]:4444".parse().expect("valid socket address")
            );
            assert_eq!(config.environment, Environment::Development);
            assert_eq!(config.origin(), origin);
            assert!(!config.cookie_secure());
        }
        Ok(())
    }

    #[test]
    fn supports_compose_binding_with_a_loopback_origin() -> Result<(), ConfigError> {
        let config = parse(
            Some("0.0.0.0:3000"),
            Some("development"),
            Some("http://127.0.0.1:3000"),
            Some("false"),
        )?;
        assert_eq!(config.bind_addr, SocketAddr::from(([0, 0, 0, 0], 3000)));
        assert!(!config.cookie_secure());
        Ok(())
    }

    #[test]
    fn rejects_invalid_or_missing_settings() {
        assert!(matches!(
            parse_database(""),
            Err(ConfigError::MissingDatabaseUrl)
        ));
        for url in [
            "sqlite://local.db",
            "postgres://localhost:invalid/latch_dev",
        ] {
            assert!(matches!(
                parse_database(url),
                Err(ConfigError::InvalidDatabaseUrl)
            ));
        }
        let origin = Some("https://app.example.test");
        assert!(matches!(
            parse(Some("localhost:3000"), None, origin, None),
            Err(ConfigError::InvalidBindAddr)
        ));
        assert!(matches!(
            parse(None, Some("prod"), origin, None),
            Err(ConfigError::InvalidAppEnvironment)
        ));
        assert!(matches!(
            parse(None, None, origin, Some("yes")),
            Err(ConfigError::InvalidCookieSecure)
        ));
        assert!(matches!(
            parse(None, None, None, None),
            Err(ConfigError::MissingOrigin)
        ));
        for origin in [
            "null",
            "https://app.example.test/",
            "https://app.example.test/path",
            "https://app.example.test:443",
            "https://user@app.example.test",
            "https://app.example.test?query",
            "ftp://app.example.test",
        ] {
            assert!(matches!(
                parse(None, None, Some(origin), None),
                Err(ConfigError::InvalidOrigin)
            ));
        }
    }

    #[test]
    fn rejects_insecure_settings_outside_explicit_loopback_development() {
        let local_http = Some("http://localhost:3000");
        assert!(matches!(
            parse(None, None, local_http, Some("false")),
            Err(ConfigError::InsecureSettings)
        ));
        assert!(matches!(
            parse(
                None,
                Some("production"),
                Some("https://app.example.test"),
                Some("false")
            ),
            Err(ConfigError::InsecureSettings)
        ));
        assert!(matches!(
            parse(
                None,
                Some("development"),
                Some("http://localhost.example.test"),
                None
            ),
            Err(ConfigError::InsecureSettings)
        ));
    }
}
