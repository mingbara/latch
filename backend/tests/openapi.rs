//! Check the OpenAPI snapshot and development routes against a PostgreSQL-backed server.

mod common;

use std::{
    collections::BTreeMap,
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::{SocketAddr, TcpStream},
    process::{Child, Command, Stdio},
    sync::mpsc,
    time::Duration,
};

use common::{TestResult, with_test_database};
use serde_json::{Value, json};
use sqlx::{ConnectOptions, postgres::PgConnectOptions};

/// Public browser origin configured in each child process.
const ORIGIN: &str = "https://latch.example.test";
/// Valid credentials for the unprivileged test user.
const CREDENTIALS: &str =
    r#"{"email":"contract@example.test","password":"fictional-test-password"}"#;
/// The online OpenAPI document's route.
const DOCUMENT: &str = "/api-docs/openapi.json";
/// Browser entry points and the assets loaded by the bundled HTML.
const UI_PATHS: &[&str] = &[
    "/swagger-ui",
    "/swagger-ui/",
    "/swagger-ui/index.html",
    "/swagger-ui/swagger-ui.css",
    "/swagger-ui/index.css",
    "/swagger-ui/swagger-ui-bundle.js",
    "/swagger-ui/swagger-ui-standalone-preset.js",
    "/swagger-ui/swagger-initializer.js",
    "/swagger-ui/favicon-32x32.png",
    "/swagger-ui/favicon-16x16.png",
];

/// Error type for fallible fixture setup and HTTP requests.
type TestError = Box<dyn std::error::Error + Send + Sync>;

/// Owns a child server and its operating-system-assigned loopback socket.
struct Server {
    /// Child to reap when the test ends or panics.
    child: Child,
    /// Local HTTP socket announced after successful startup.
    addr: SocketAddr,
}

/// Start and query the real server binary with the test database.
impl Server {
    /// Wait for the server to bind, without reserving a port before startup.
    fn start(options: &PgConnectOptions, mode: Option<&str>) -> Result<Self, TestError> {
        let mut command = Command::new(env!("CARGO_BIN_EXE_server"));
        command
            .env_clear()
            .env("DATABASE_URL", options.to_url_lossy().as_str())
            .env("APP_ORIGIN", ORIGIN)
            .env("BIND_ADDR", "127.0.0.1:0")
            .env("RUST_LOG", "warn,latch::app::server=info")
            .stdout(Stdio::piped());
        if let Some(mode) = mode {
            command.env("APP_ENV", mode);
        }

        let mut server = Self {
            child: command.spawn()?,
            addr: "127.0.0.1:0".parse()?,
        };
        let stdout = server.child.stdout.take().ok_or("missing server stdout")?;
        let (started, ready) = mpsc::channel();
        let _logs = std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if let Some(addr) = line
                    .split_once("bind_addr=")
                    .and_then(|(_, tail)| tail.split_whitespace().next())
                {
                    let _: Result<_, _> = started.send(addr.parse::<SocketAddr>());
                }
                if line.contains("server command failed") {
                    eprintln!("{line}");
                }
            }
        });
        server.addr = ready.recv_timeout(Duration::from_secs(20))??;
        Ok(server)
    }

    /// Send one HTTP/1.0 request and read the uncompressed, close-delimited response.
    fn request(
        &self,
        method: &str,
        path: &str,
        headers: &[(&str, &str)],
        body: &str,
    ) -> Result<Reply, TestError> {
        let timeout = Duration::from_secs(10);
        let mut socket = TcpStream::connect_timeout(&self.addr, timeout)?;
        socket.set_read_timeout(Some(timeout))?;
        socket.set_write_timeout(Some(timeout))?;
        write!(
            socket,
            "{method} {path} HTTP/1.0\r\nHost: {}\r\nContent-Length: {}\r\n",
            self.addr,
            body.len(),
        )?;
        for (name, value) in headers {
            write!(socket, "{name}: {value}\r\n")?;
        }
        write!(socket, "\r\n{body}")?;

        let mut bytes = Vec::new();
        socket.read_to_end(&mut bytes)?;
        let mut sections = bytes.splitn(2, |byte| *byte == b'\n');
        let status_line = std::str::from_utf8(sections.next().ok_or("missing HTTP status line")?)?;
        let status = status_line
            .split_whitespace()
            .nth(1)
            .ok_or("missing HTTP status")?
            .parse()?;
        let rest = sections.next().ok_or("missing HTTP headers")?;
        let mut headers = BTreeMap::new();
        let mut reader = BufReader::new(rest);
        loop {
            let mut line = String::new();
            if reader.read_line(&mut line)? == 0 {
                return Err("missing HTTP header terminator".into());
            }
            if line == "\r\n" {
                break;
            }
            let (name, value) = line.split_once(':').ok_or("invalid HTTP header")?;
            headers.insert(name.to_ascii_lowercase(), value.trim().to_owned());
        }
        let mut body = Vec::new();
        reader.read_to_end(&mut body)?;
        Ok(Reply {
            status,
            headers,
            body,
        })
    }

    /// Fetch a route without credentials.
    fn get(&self, path: &str) -> Result<Reply, TestError> {
        self.request("GET", path, &[], "")
    }
}

/// Reap the child before the fixture destroys the database.
impl Drop for Server {
    /// Terminate the dedicated process even when an assertion unwinds.
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Response status, normalized headers, and raw bytes received over the wire.
struct Reply {
    /// Numeric HTTP status.
    status: u16,
    /// Headers keyed by their lowercased names.
    headers: BTreeMap<String, String>,
    /// Body bytes, which may hold binary assets.
    body: Vec<u8>,
}

/// Decode a response and compare common parts of the documented HTTP contract.
impl Reply {
    /// Parse an application/json body.
    fn json(&self) -> Result<Value, TestError> {
        assert_eq!(self.headers["content-type"], "application/json");
        Ok(serde_json::from_slice(&self.body)?)
    }

    /// Check a stable application error response.
    fn check_error(&self, status: u16, code: &str) -> TestResult {
        assert_eq!(self.status, status);
        let body = self.json()?;
        assert_eq!(body["error"]["code"], code);
        assert!(
            body["error"]["message"]
                .as_str()
                .is_some_and(|text| !text.is_empty())
        );
        assert_eq!(
            body["error"]
                .as_object()
                .ok_or("missing error object")?
                .len(),
            2
        );
        Ok(())
    }

    /// Require the actual response status, media type, and common headers in the document.
    fn check_documented(&self, contract: &Value, path: &str, method: &str) {
        let definition = &contract["paths"][path][method]["responses"][self.status.to_string()];
        assert!(
            definition.is_object(),
            "undocumented {method} {path} {}",
            self.status
        );
        if let Some(media) = self.headers.get("content-type") {
            let content = &definition["content"][media];
            assert!(content["schema"].is_object());
            if self.status >= 400 {
                let body = self.json().expect("documented JSON error body");
                let code = body["error"]["code"].as_str().expect("stable error code");
                assert_eq!(content["examples"][code]["value"], body);
            }
        } else {
            assert!(self.body.is_empty());
            assert!(definition["content"].is_null());
        }
        for header in ["cache-control", "x-request-id", "set-cookie"] {
            if let Some(actual) = self.headers.get(header) {
                assert!(
                    definition["headers"].as_object().is_some_and(|headers| {
                        headers.keys().any(|key| key.eq_ignore_ascii_case(header))
                    }),
                    "undocumented {header} on {method} {path} {}",
                    self.status
                );
                if header == "cache-control" {
                    assert_eq!(actual, "no-store");
                }
            }
        }
    }
}

#[tokio::test]
async fn development_serves_identical_snapshot_and_interactive_ui() -> TestResult {
    with_test_database(|options| async move {
        tokio::task::spawn_blocking(move || {
            let server = Server::start(&options, Some("development"))?;
            let document = server.get(DOCUMENT)?;
            assert_eq!(document.status, 200);
            let contract = document.json()?;
            assert!(
                contract["openapi"]
                    .as_str()
                    .is_some_and(|value| value.starts_with("3.1."))
            );

            let alias = server.get(UI_PATHS[0])?;
            assert_eq!(alias.status, 303);
            assert_eq!(alias.headers["location"], "/swagger-ui/");
            for path in &UI_PATHS[1..] {
                let asset = server.get(path)?;
                assert_eq!(asset.status, 200, "{path}");
                assert!(!asset.body.is_empty(), "{path}");
            }
            let index = server.get("/swagger-ui/")?;
            assert!(index.headers["content-type"].starts_with("text/html"));
            assert!(index.headers["content-security-policy"].contains("default-src 'self'"));
            assert!(String::from_utf8(index.body)?.contains("swagger-initializer.js"));
            let script = server.get("/swagger-ui/swagger-initializer.js")?;
            let script = String::from_utf8(script.body)?;
            assert!(script.contains(DOCUMENT) && script.contains("X-CSRF-Protection"));
            assert!(script.contains("validatorUrl: null") && script.contains("same-origin"));

            check_auth_contract(&server, &contract)?;
            let expected = fs::read(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../contracts/openapi.json"
            ))?;
            assert!(
                document.body == expected,
                "served OpenAPI JSON drifted from its snapshot"
            );
            Ok(())
        })
        .await?
    })
    .await
}

/// Exercise the successful session flow and representative validation and authorization errors.
fn check_auth_contract(server: &Server, contract: &Value) -> TestResult {
    let ready = server.get("/ready")?;
    assert_eq!(ready.status, 200);
    assert_eq!(ready.json()?, json!({"status":"ready"}));
    ready.check_documented(contract, "/ready", "get");

    let headers = [
        ("Origin", ORIGIN),
        ("Content-Type", "application/json"),
        ("X-CSRF-Protection", "1"),
    ];
    let register = "/auth/register";
    let rejected = server.request("POST", register, &headers[..2], CREDENTIALS)?;
    rejected.check_error(403, "csrf_rejected")?;
    rejected.check_documented(contract, register, "post");

    let invalid = server.request("POST", register, &headers, r#"{"email":0,"password":0}"#)?;
    invalid.check_error(422, "invalid_fields")?;
    invalid.check_documented(contract, register, "post");

    let registered = server.request("POST", register, &headers, CREDENTIALS)?;
    assert_eq!(registered.status, 201);
    assert!(!registered.headers.contains_key("set-cookie"));
    registered.check_documented(contract, register, "post");
    let account = registered.json()?;
    assert_eq!(account["email"], "contract@example.test");
    assert_eq!(account["is_active"], true);
    let description = &contract["paths"][register]["post"]["responses"]["201"]["content"]["application/json"]
        ["schema"];
    let pointer = description["$ref"]
        .as_str()
        .ok_or("missing account schema reference")?;
    let properties = contract
        .pointer(
            pointer
                .strip_prefix('#')
                .ok_or("external schema reference")?,
        )
        .and_then(|schema| schema["properties"].as_object())
        .ok_or("missing account properties")?;
    assert!(
        account
            .as_object()
            .is_some_and(|fields| fields.keys().eq(properties.keys()))
    );

    let login = "/auth/login";
    let signed_in = server.request("POST", login, &headers, CREDENTIALS)?;
    assert_eq!(signed_in.status, 200);
    signed_in.check_documented(contract, login, "post");
    let (cookie, attributes) = signed_in.headers["set-cookie"]
        .split_once("; ")
        .ok_or("missing cookie attributes")?;
    assert!(cookie.starts_with("latch_session="));
    assert!(attributes.contains("HttpOnly"));
    let cookie_headers = [("Cookie", cookie)];

    let me = server.request("GET", "/auth/me", &cookie_headers, "")?;
    assert_eq!(me.status, 200);
    assert_eq!(me.json()?["id"], account["id"]);
    me.check_documented(contract, "/auth/me", "get");

    let users = server.request("GET", "/users", &cookie_headers, "")?;
    users.check_error(403, "permission_denied")?;
    users.check_documented(contract, "/users", "get");

    let logout = "/auth/logout";
    let signed_out = server.request(
        "POST",
        logout,
        &[headers[0], headers[2], cookie_headers[0]],
        "",
    )?;
    assert_eq!(signed_out.status, 204);
    assert!(signed_out.headers["set-cookie"].starts_with("latch_session=;"));
    signed_out.check_documented(contract, logout, "post");

    let revoked = server.request("GET", "/auth/me", &cookie_headers, "")?;
    revoked.check_error(401, "unauthenticated")?;
    revoked.check_documented(contract, "/auth/me", "get");
    Ok(())
}

#[tokio::test]
async fn production_in_both_modes_preserves_api_and_hides_documentation() -> TestResult {
    with_test_database(|options| async move {
        let pool = sqlx::PgPool::connect_with(options.clone()).await?;
        latch::database::initialize(&pool).await?;
        pool.close().await;

        tokio::task::spawn_blocking(move || {
            for mode in [None, Some("production")] {
                let server = Server::start(&options, mode)?;
                for path in UI_PATHS.iter().copied().chain([DOCUMENT]) {
                    server.get(path)?.check_error(404, "not_found")?;
                }
                let ready = server.get("/ready")?;
                assert_eq!(ready.status, 200);
                assert_eq!(ready.json()?, json!({"status":"ready"}));
                let me = server.get("/auth/me")?;
                me.check_error(401, "unauthenticated")?;
                assert_eq!(me.headers["cache-control"], "no-store");
            }
            Ok(())
        })
        .await?
    })
    .await
}
