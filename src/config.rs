//! Startup configuration for the HTTP server and database migrations.
//!
//! Database connection options are parsed separately so the migration command
//! can run with only its PostgreSQL credentials.

use std::{
    collections::HashSet,
    env,
    net::{IpAddr, SocketAddr},
};

use sqlx::postgres::PgConnectOptions;
use thiserror::Error;
use url::{Host, Url};

/// IPv4 loopback listener used when `BIND_ADDR` is unset.
const DEFAULT_BIND_ADDR: SocketAddr =
    SocketAddr::new(std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST), 3000);
/// Number of simultaneous password hashes allowed by default.
pub(crate) const DEFAULT_HASH_CONCURRENCY: usize = 2;

/// Selects startup, transport, and development documentation policies.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Environment {
    /// Apply migrations at startup, mount API documentation, and permit a loopback HTTP origin.
    Development,
    /// Verify the schema at startup and require an HTTPS origin and secure cookies.
    Production,
}

/// Validated environment settings for a single server process.
///
/// Settings are read once before the listener starts.
pub struct Config {
    /// Parsed PostgreSQL options, which may contain credentials.
    pub(crate) database: PgConnectOptions,
    /// Local socket address for the HTTP listener.
    pub(crate) bind_addr: SocketAddr,
    /// Startup mode governing schema initialization, transport, and documentation routes.
    pub(crate) environment: Environment,
    /// Canonical browser origin used by the CSRF check.
    pub(crate) origin: String,
    /// Whether session cookies must have the Secure attribute.
    cookie_secure: bool,
    /// Maximum number of blocking password hash tasks.
    pub(crate) hash_concurrency: usize,
    /// Exact socket peer addresses allowed to supply an overwritten client IP.
    pub(crate) trusted_proxy_ips: HashSet<IpAddr>,
}

/// Invalid or missing startup settings.
#[derive(Debug, Error)]
pub enum ConfigError {
    /// The database URL is unset or empty.
    #[error("DATABASE_URL is required")]
    MissingDatabaseUrl,
    /// The database URL is malformed, uses another scheme, or contains invalid Unicode.
    #[error("DATABASE_URL must be a valid PostgreSQL URL")]
    InvalidDatabaseUrl,
    /// The bind address is not a socket address with a numeric IP and port.
    #[error("BIND_ADDR must be a valid IP address and port")]
    InvalidBindAddr,
    /// The application environment is neither development nor production.
    #[error("APP_ENV must be development or production")]
    InvalidAppEnvironment,
    /// No browser origin is configured.
    #[error("APP_ORIGIN is required")]
    MissingOrigin,
    /// The browser origin is not a canonical HTTP or HTTPS origin.
    #[error("APP_ORIGIN must be a canonical HTTP or HTTPS origin")]
    InvalidOrigin,
    /// The cookie setting is not the literal `true` or `false`.
    #[error("COOKIE_SECURE must be true or false")]
    InvalidCookieSecure,
    /// The hash concurrency is not an integer in the inclusive range 1 to 32.
    #[error("HASH_CONCURRENCY must be an integer from 1 to 32")]
    InvalidHashConcurrency,
    /// The trusted proxy list contains a value other than a plain IP address.
    #[error("TRUSTED_PROXY_IPS must contain comma-separated IP addresses")]
    InvalidTrustedProxyIps,
    /// An HTTP origin or an insecure cookie setting was used outside loopback development.
    #[error("HTTP origins and insecure cookies require development mode and a loopback origin")]
    InsecureSettings,
}

/// Parses environment values and exposes settings used by HTTP callers.
impl Config {
    /// Read and validate process settings without opening a database connection.
    ///
    /// `DATABASE_URL` and `APP_ORIGIN` are required. Defaults use production
    /// mode, secure cookies, `127.0.0.1:3000`, and two concurrent password hashes.
    /// HTTP origins and insecure cookies require explicit development mode and a
    /// loopback origin. The trusted proxy list defaults to empty.
    ///
    /// # Errors
    ///
    /// Returns a [`ConfigError`] if a required setting is missing, a setting is
    /// malformed, or the environment, origin, and cookie settings conflict.
    pub fn from_env() -> Result<Self, ConfigError> {
        let database = database_from_env()?;
        let bind_addr = optional_env("BIND_ADDR", ConfigError::InvalidBindAddr)?;
        let environment = optional_env("APP_ENV", ConfigError::InvalidAppEnvironment)?;
        let origin = optional_env("APP_ORIGIN", ConfigError::InvalidOrigin)?;
        let cookie_secure = optional_env("COOKIE_SECURE", ConfigError::InvalidCookieSecure)?;
        let hash_concurrency =
            optional_env("HASH_CONCURRENCY", ConfigError::InvalidHashConcurrency)?;
        let trusted_proxy_ips =
            optional_env("TRUSTED_PROXY_IPS", ConfigError::InvalidTrustedProxyIps)?;
        Self::parse(
            database,
            bind_addr.as_deref(),
            environment.as_deref(),
            origin.as_deref(),
            cookie_secure.as_deref(),
            hash_concurrency.as_deref(),
            trusted_proxy_ips.as_deref(),
        )
    }

    /// Return the exact browser origin accepted by the state-changing request checks.
    pub fn origin(&self) -> &str {
        &self.origin
    }

    /// Return whether the session cookie policy requires the Secure attribute.
    pub fn cookie_secure(&self) -> bool {
        self.cookie_secure
    }

    /// Validate supplied values and apply defaults to missing optional settings.
    fn parse(
        database: PgConnectOptions,
        bind_addr: Option<&str>,
        environment: Option<&str>,
        origin: Option<&str>,
        cookie_secure: Option<&str>,
        hash_concurrency: Option<&str>,
        trusted_proxy_ips: Option<&str>,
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
            trusted_proxy_ips: parse_trusted_proxy_ips(trusted_proxy_ips)?,
        })
    }
}

/// Parse exact IPv4 and IPv6 addresses, treating a blank value as an empty list.
fn parse_trusted_proxy_ips(value: Option<&str>) -> Result<HashSet<IpAddr>, ConfigError> {
    let value = value.unwrap_or_default().trim();
    if value.is_empty() {
        return Ok(HashSet::new());
    }
    value
        .split(',')
        .map(|address| {
            address
                .trim()
                .parse()
                .map_err(|_| ConfigError::InvalidTrustedProxyIps)
        })
        .collect()
}

/// Parse a hash concurrency limit between 1 and 32, or use the default.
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

/// Read PostgreSQL connection settings without loading other server variables.
///
/// # Errors
///
/// Returns [`ConfigError::MissingDatabaseUrl`] for an unset or empty value and
/// [`ConfigError::InvalidDatabaseUrl`] for malformed input.
pub(crate) fn database_from_env() -> Result<PgConnectOptions, ConfigError> {
    let value = optional_env("DATABASE_URL", ConfigError::InvalidDatabaseUrl)?
        .ok_or(ConfigError::MissingDatabaseUrl)?;
    parse_database(&value)
}

/// Read an optional Unicode environment variable and preserve the error for invalid encoding.
fn optional_env(name: &str, invalid: ConfigError) -> Result<Option<String>, ConfigError> {
    match env::var(name) {
        Ok(value) => Ok(Some(value)),
        Err(env::VarError::NotPresent) => Ok(None),
        Err(env::VarError::NotUnicode(_)) => Err(invalid),
    }
}

/// Parse a PostgreSQL URL and report failures without exposing the supplied value.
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
    //! Configuration checks that avoid modifying the process environment.
    use super::*;

    /// Parse server settings with a fixed test URL and the default hash concurrency.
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
            None,
        )
    }

    #[test]
    fn accepts_exact_proxy_addresses_and_defaults_to_trusting_none() -> Result<(), ConfigError> {
        assert!(parse_trusted_proxy_ips(None)?.is_empty());
        assert!(parse_trusted_proxy_ips(Some(" "))?.is_empty());
        let proxies = parse_trusted_proxy_ips(Some("192.0.2.10, 2001:db8::1"))?;
        assert_eq!(proxies.len(), 2);
        assert!(proxies.contains(&"192.0.2.10".parse::<IpAddr>().unwrap()));
        assert!(proxies.contains(&"2001:db8::1".parse::<IpAddr>().unwrap()));
        for value in [
            "192.0.2.0/24",
            "proxy.example.test",
            "192.0.2.10:80",
            "192.0.2.10,",
        ] {
            assert!(matches!(
                parse_trusted_proxy_ips(Some(value)),
                Err(ConfigError::InvalidTrustedProxyIps)
            ));
        }
        Ok(())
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
