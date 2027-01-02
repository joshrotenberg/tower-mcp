//! `http.auth` end to end: a real server on a free port, a real HTTP client,
//! keys generated here, and a JWKS endpoint served from the test.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use aws_lc_rs::encoding::{AsDer, Pkcs8V1Der, PublicKeyX509Der};
use aws_lc_rs::signature::KeyPair as _;
use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use jsonwebtoken::{Algorithm, EncodingKey, Header};
use reqwest::StatusCode;
use serde_json::{Value, json};
use tower_mcp_host::{BoxFuture, Failure, Host, Invocation, Output, Server, ServerSpec, ctx};

/// The only handler: reports who the engine says is calling.
struct WhoAmI;

impl Host for WhoAmI {
    fn invoke(&self, call: Invocation) -> BoxFuture<Result<Output, Failure>> {
        Box::pin(async move {
            let identity = ctx::ctx_op_sync(&call.ctx, "auth", &Value::Null)
                .expect("auth is a synchronous operation")?;
            Ok(Output::Structured(json!({ "auth": identity })))
        })
    }
}

fn spec(auth: Value) -> Result<ServerSpec, serde_json::Error> {
    serde_json::from_value(json!({
        "name": "auth-test",
        "tools": [{"name": "whoami", "handler": 0}, {"name": "admin", "handler": 0}],
        "http": {"host": "127.0.0.1", "port": 0, "sseResponses": false, "auth": auth},
    }))
}

struct Running {
    address: SocketAddr,
    stop: Option<tokio::sync::oneshot::Sender<()>>,
    http: reqwest::Client,
}

impl Drop for Running {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
    }
}

async fn try_start(auth: Value) -> Result<Running, String> {
    serve(spec(auth).map_err(|e| e.to_string())?).await
}

async fn serve(spec: ServerSpec) -> Result<Running, String> {
    let server = Server::build(spec, Arc::new(WhoAmI)).map_err(|e| e.to_string())?;
    let listener = server.bind().await.map_err(|e| e.to_string())?;
    let address = listener.local_addr().unwrap();
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let (failed, mut failure) = tokio::sync::mpsc::channel::<String>(1);
    tokio::spawn(async move {
        let result = server
            .serve_http(listener, async move {
                let _ = stopped.await;
            })
            .await;
        if let Err(e) = result {
            let _ = failed.send(e.to_string()).await;
        }
    });
    let http = reqwest::Client::builder().no_proxy().build().unwrap();
    // Serving starts once the auth setup (a JWKS fetch, for one) is done, so
    // wait until the server answers or reports why it will not.
    for _ in 0..200 {
        if let Ok(message) = failure.try_recv() {
            return Err(message);
        }
        if http.get(format!("http://{address}/")).send().await.is_ok() {
            return Ok(Running {
                address,
                stop: Some(stop),
                http,
            });
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    match failure.try_recv() {
        Ok(message) => Err(message),
        Err(_) => Err("the server did not start".into()),
    }
}

async fn start(auth: Value) -> Running {
    try_start(auth).await.expect("the server starts")
}

/// A credential as a request carries it.
#[derive(Clone, Copy)]
enum With<'a> {
    Nothing,
    Bearer(&'a str),
    Header(&'a str, &'a str),
}

struct Reply {
    status: StatusCode,
    challenge: Option<String>,
    session: Option<String>,
    body: Value,
}

impl Reply {
    fn challenge(&self) -> &str {
        self.challenge.as_deref().unwrap_or_default()
    }

    /// The identity the handler saw.
    fn identity(&self) -> &Value {
        assert_eq!(self.status, StatusCode::OK, "{}", self.body);
        &self.body["result"]["structuredContent"]["auth"]
    }
}

impl Running {
    fn url(&self) -> String {
        format!("http://{}/mcp", self.address)
    }

    async fn send(&self, request: reqwest::RequestBuilder, with: With<'_>) -> Reply {
        let request = match with {
            With::Nothing => request,
            With::Bearer(token) => request.header("Authorization", format!("Bearer {token}")),
            With::Header(name, value) => request.header(name, value),
        };
        let response = request.send().await.unwrap();
        let header = |name: &str| {
            response
                .headers()
                .get(name)
                .map(|v| v.to_str().unwrap().to_string())
        };
        let (status, challenge, session) = (
            response.status(),
            header("www-authenticate"),
            header("mcp-session-id"),
        );
        let text = response.text().await.unwrap();
        Reply {
            status,
            challenge,
            session,
            body: serde_json::from_str(&text).unwrap_or(Value::String(text)),
        }
    }

    async fn post(&self, with: With<'_>, session: Option<&str>, body: Value) -> Reply {
        let mut request = self
            .http
            .post(self.url())
            .header("Accept", "application/json, text/event-stream")
            .json(&body);
        if let Some(session) = session {
            request = request
                .header("Mcp-Session-Id", session)
                .header("MCP-Protocol-Version", "2025-06-18");
        }
        self.send(request, with).await
    }

    async fn initialize(&self, with: With<'_>) -> Reply {
        let body = json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
            "protocolVersion": "2025-06-18", "capabilities": {},
            "clientInfo": {"name": "auth-test", "version": "1"}}});
        self.post(with, None, body).await
    }

    /// Open a session, as a client does.
    async fn session(&self, with: With<'_>) -> String {
        let reply = self.initialize(with).await;
        assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
        let session = reply.session.expect("a session id");
        let done = json!({"jsonrpc": "2.0", "method": "notifications/initialized"});
        let reply = self.post(with, Some(&session), done).await;
        assert!(reply.status.is_success(), "{}", reply.body);
        session
    }

    async fn call(&self, with: With<'_>, session: &str, tool: &str) -> Reply {
        let body = json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call",
            "params": {"name": tool, "arguments": {}}});
        self.post(with, Some(session), body).await
    }

    /// Open a session and ask the handler who is calling.
    async fn whoami(&self, with: With<'_>) -> Value {
        let session = self.session(with).await;
        self.call(with, &session, "whoami").await.identity().clone()
    }

    /// The same question on the stateless 2026-07-28 protocol.
    async fn whoami_stateless(&self, with: With<'_>) -> Reply {
        let body = json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {
            "name": "whoami", "arguments": {}, "_meta": {
                "io.modelcontextprotocol/protocolVersion": "2026-07-28",
                "io.modelcontextprotocol/clientCapabilities": {},
                "io.modelcontextprotocol/clientInfo": {"name": "auth-test", "version": "1"}}}});
        let request = self
            .http
            .post(self.url())
            .header("Accept", "application/json, text/event-stream")
            .header("MCP-Protocol-Version", "2026-07-28")
            .header("Mcp-Method", "tools/call")
            .header("Mcp-Name", "whoami")
            .json(&body);
        self.send(request, with).await
    }

    /// One caller must not be able to use, or end, another caller's session.
    async fn assert_sessions_are_bound(&self, owner: With<'_>, other: With<'_>) {
        let session = self.session(owner).await;
        let stolen = self.call(other, &session, "whoami").await;
        assert_eq!(stolen.status, StatusCode::NOT_FOUND, "{}", stolen.body);
        assert_eq!(stolen.body["error"]["code"], -32005, "{}", stolen.body);
        let anonymous = self.call(With::Nothing, &session, "whoami").await;
        assert_eq!(anonymous.status, StatusCode::UNAUTHORIZED);

        let delete = |with| {
            let request = self
                .http
                .delete(self.url())
                .header("Mcp-Session-Id", &session)
                .header("MCP-Protocol-Version", "2025-06-18");
            self.send(request, with)
        };
        assert_eq!(delete(other).await.status, StatusCode::NOT_FOUND);
        let still = self.call(owner, &session, "whoami").await;
        assert_eq!(still.status, StatusCode::OK, "{}", still.body);
        assert!(delete(owner).await.status.is_success());
        let gone = self.call(owner, &session, "whoami").await;
        assert_eq!(gone.status, StatusCode::NOT_FOUND);
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

fn pem(label: &str, der: &[u8]) -> String {
    let body = STANDARD.encode(der);
    let lines: Vec<&str> = body
        .as_bytes()
        .chunks(64)
        .map(|chunk| std::str::from_utf8(chunk).unwrap())
        .collect();
    format!(
        "-----BEGIN {label}-----\n{}\n-----END {label}-----\n",
        lines.join("\n")
    )
}

/// A signing key generated for one test, with its public half in the forms a
/// server is configured with.
struct Signer {
    algorithm: Algorithm,
    key: EncodingKey,
    kid: Option<String>,
    public_pem: String,
    jwk: Value,
}

impl Signer {
    fn rsa(kid: &str) -> Self {
        let pair =
            aws_lc_rs::rsa::KeyPair::generate(aws_lc_rs::rsa::KeySize::Rsa2048).expect("RSA key");
        let private: Pkcs8V1Der = pair.as_der().unwrap();
        let public = pair.public_key();
        let spki: PublicKeyX509Der = public.as_der().unwrap();
        let b64 = |bytes: &[u8]| URL_SAFE_NO_PAD.encode(bytes);
        Self {
            algorithm: Algorithm::RS256,
            key: EncodingKey::from_rsa_pem(pem("PRIVATE KEY", private.as_ref()).as_bytes())
                .unwrap(),
            kid: Some(kid.to_string()),
            public_pem: pem("PUBLIC KEY", spki.as_ref()),
            jwk: json!({"kty": "RSA", "use": "sig", "alg": "RS256", "kid": kid,
                "n": b64(public.modulus().big_endian_without_leading_zero()),
                "e": b64(public.exponent().big_endian_without_leading_zero())}),
        }
    }

    fn ec(kid: &str) -> Self {
        let rng = aws_lc_rs::rand::SystemRandom::new();
        let pkcs8 = aws_lc_rs::signature::EcdsaKeyPair::generate_pkcs8(
            &aws_lc_rs::signature::ECDSA_P256_SHA256_FIXED_SIGNING,
            &rng,
        )
        .expect("EC key");
        let pair = aws_lc_rs::signature::EcdsaKeyPair::from_pkcs8(
            &aws_lc_rs::signature::ECDSA_P256_SHA256_FIXED_SIGNING,
            pkcs8.as_ref(),
        )
        .unwrap();
        let spki: PublicKeyX509Der = pair.public_key().as_der().unwrap();
        // Uncompressed point: 0x04, then x and y, 32 bytes each.
        let point = pair.public_key().as_ref();
        let b64 = |bytes: &[u8]| URL_SAFE_NO_PAD.encode(bytes);
        Self {
            algorithm: Algorithm::ES256,
            key: EncodingKey::from_ec_pem(pem("PRIVATE KEY", pkcs8.as_ref()).as_bytes()).unwrap(),
            kid: Some(kid.to_string()),
            public_pem: pem("PUBLIC KEY", spki.as_ref()),
            jwk: json!({"kty": "EC", "use": "sig", "alg": "ES256", "crv": "P-256", "kid": kid,
                "x": b64(&point[1..33]), "y": b64(&point[33..65])}),
        }
    }

    fn hmac(secret: &str) -> Self {
        Self {
            algorithm: Algorithm::HS256,
            key: EncodingKey::from_secret(secret.as_bytes()).unwrap(),
            kid: None,
            public_pem: String::new(),
            jwk: Value::Null,
        }
    }

    fn sign(&self, claims: Value) -> String {
        let mut header = Header::new(self.algorithm);
        header.kid = self.kid.clone();
        jsonwebtoken::encode(&header, &claims, &self.key).unwrap()
    }
}

const ISSUER: &str = "https://issuer.example";
const AUDIENCE: &str = "https://mcp.example/mcp";

fn claims(subject: &str, scope: &str) -> Value {
    json!({"sub": subject, "iss": ISSUER, "aud": AUDIENCE, "scope": scope,
        "exp": now() + 600, "tenant": "acme"})
}

fn without(mut claims: Value, name: &str) -> Value {
    claims.as_object_mut().unwrap().remove(name);
    claims
}

fn with(mut claims: Value, name: &str, value: Value) -> Value {
    claims[name] = value;
    claims
}

/// Serve a JWKS document, as an authorization server does.
async fn serve_jwks(keys: &[&Signer]) -> String {
    let document = json!({"keys": keys.iter().map(|k| k.jwk.clone()).collect::<Vec<_>>()});
    let app = axum::Router::new().route(
        "/jwks.json",
        axum::routing::get(move || {
            let document = document.clone();
            async move { axum::Json(document) }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await });
    format!("http://{address}/jwks.json")
}

/// The JWT checks every key source must make. `good` signs acceptable tokens,
/// `stranger` is a key the server was not given.
async fn assert_jwt_matrix(server: &Running, good: &Signer, stranger: &Signer) {
    // No credential: 401 and a bare challenge (RFC 6750 section 3).
    let reply = server.initialize(With::Nothing).await;
    assert_eq!(reply.status, StatusCode::UNAUTHORIZED);
    assert_eq!(reply.challenge(), "Bearer");
    assert_eq!(reply.body["error"]["code"], -32007, "{}", reply.body);

    let refused = async |token: String, why: &str| {
        let reply = server.initialize(With::Bearer(&token)).await;
        assert_eq!(reply.status, StatusCode::UNAUTHORIZED, "{why}");
        assert!(
            reply
                .challenge()
                .starts_with("Bearer error=\"invalid_token\""),
            "{why}: {}",
            reply.challenge()
        );
        assert!(reply.session.is_none(), "{why}: a session was created");
    };
    refused("not-a-jwt".into(), "garbage").await;
    refused(stranger.sign(claims("eve", "read")), "wrong key").await;
    let expired = with(claims("alice", "read"), "exp", json!(now() - 3600));
    refused(good.sign(expired), "expired").await;
    let audience = with(
        claims("alice", "read"),
        "aud",
        json!("https://other.example"),
    );
    refused(good.sign(audience), "wrong audience").await;
    refused(
        good.sign(without(claims("alice", "read"), "aud")),
        "no audience",
    )
    .await;
    let issuer = with(
        claims("alice", "read"),
        "iss",
        json!("https://evil.example"),
    );
    refused(good.sign(issuer), "wrong issuer").await;
    refused(
        good.sign(without(claims("alice", "read"), "iss")),
        "no issuer",
    )
    .await;
    // A token whose payload was changed after signing.
    let token = good.sign(claims("alice", "read"));
    let mut parts: Vec<String> = token.split('.').map(String::from).collect();
    parts[1] = URL_SAFE_NO_PAD.encode(claims("admin", "read admin").to_string());
    refused(parts.join("."), "tampered payload").await;
    // An unsigned token.
    let header = URL_SAFE_NO_PAD.encode(r#"{"alg":"none","typ":"JWT"}"#);
    refused(format!("{header}.{}.", parts[1]), "alg none").await;
    // A token signed with the server's public key used as an HMAC secret.
    if !good.public_pem.is_empty() {
        let confused = Signer::hmac(&good.public_pem);
        refused(
            confused.sign(claims("alice", "read")),
            "algorithm confusion",
        )
        .await;
    }

    // A valid token without the required scope: 403, and what is missing.
    let reply = server
        .initialize(With::Bearer(&good.sign(claims("alice", "other"))))
        .await;
    assert_eq!(reply.status, StatusCode::FORBIDDEN);
    assert_eq!(
        reply.challenge(),
        "Bearer error=\"insufficient_scope\", scope=\"read\""
    );

    // A valid token: the handler sees who it is.
    let token = good.sign(claims("alice", "read write"));
    let identity = server.whoami(With::Bearer(&token)).await;
    assert_eq!(identity["subject"], "alice");
    assert_eq!(identity["scopes"], json!(["read", "write"]));
    assert_eq!(identity["token_type"], "jwt");
    assert_eq!(identity["claims"]["tenant"], "acme");
    assert_eq!(identity["claims"]["iss"], ISSUER);
    // The array form of `aud` is accepted when it names this server.
    let many = with(
        claims("alice", "read"),
        "aud",
        json!(["https://other.example", AUDIENCE]),
    );
    let identity = server.whoami(With::Bearer(&good.sign(many))).await;
    assert_eq!(identity["subject"], "alice");

    // Per-tool scopes: `admin` needs a scope `read` does not give.
    let session = server.session(With::Bearer(&token)).await;
    let reply = server.call(With::Bearer(&token), &session, "admin").await;
    assert_eq!(reply.body["error"]["code"], -32007, "{}", reply.body);
    let admin = good.sign(claims("alice", "read admin"));
    let reply = server.call(With::Bearer(&admin), &session, "admin").await;
    assert_eq!(reply.identity()["subject"], "alice");

    // Stateless protocol: the identity reaches the handler there as well.
    let reply = server.whoami_stateless(With::Bearer(&token)).await;
    assert_eq!(reply.identity()["subject"], "alice");
    let reply = server.whoami_stateless(With::Nothing).await;
    assert_eq!(reply.status, StatusCode::UNAUTHORIZED);

    let bob = good.sign(claims("bob", "read"));
    server
        .assert_sessions_are_bound(With::Bearer(&token), With::Bearer(&bob))
        .await;
}

fn jwt_spec(key: Value) -> Value {
    let mut spec = json!({"type": "jwt", "issuer": ISSUER, "audience": AUDIENCE,
        "requiredScopes": ["read"], "toolScopes": {"admin": ["admin"]}});
    spec.as_object_mut()
        .unwrap()
        .extend(key.as_object().unwrap().clone());
    spec
}

/// The engine's transport holds one layer; authentication must add its scope
/// layer to whatever else the spec asked for, not replace it.
#[tokio::test(flavor = "multi_thread")]
async fn other_transport_layers_survive() {
    for auth in [
        json!({"type": "bearer", "tokens": ["t"]}),
        json!({"type": "oauth", "secret": "a-shared-secret-of-reasonable-length",
            "authorizationServers": [ISSUER]}),
    ] {
        let oauth = auth["type"] == "oauth";
        let mut spec = spec(auth).unwrap();
        spec.unknown_tool_result = Some("no tool called {name}".into());
        let server = serve(spec).await.unwrap();
        let token = if oauth {
            let claims = with(claims("alice", ""), "aud", json!(server.url()));
            Signer::hmac("a-shared-secret-of-reasonable-length").sign(claims)
        } else {
            "t".to_string()
        };
        let session = server.session(With::Bearer(&token)).await;
        let reply = server.call(With::Bearer(&token), &session, "missing").await;
        assert_eq!(reply.body["result"]["isError"], true, "{}", reply.body);
        assert_eq!(
            reply.body["result"]["content"][0]["text"],
            "no tool called missing"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn no_auth_means_no_identity() {
    let server = start(Value::Null).await;
    assert_eq!(server.whoami(With::Nothing).await, Value::Null);
}

#[tokio::test(flavor = "multi_thread")]
async fn bearer_tokens() {
    // SAFETY: no other thread of this test binary reads or writes this name.
    unsafe { std::env::set_var("TOWER_MCP_AUTH_TEST_TOKEN", "from-the-environment") };
    let server = start(json!({"type": "bearer", "tokens": [
        "plain-token",
        {"env": "TOWER_MCP_AUTH_TEST_TOKEN"},
        {"token": "alice-token", "subject": "alice", "scopes": ["read", "admin"],
         "claims": {"team": "core", "sub": "ignored"}},
        {"token": "bob-token", "subject": "bob", "scopes": ["read"]},
    ], "toolScopes": {"admin": ["admin"]}}))
    .await;

    let reply = server.initialize(With::Nothing).await;
    assert_eq!(reply.status, StatusCode::UNAUTHORIZED);
    assert_eq!(reply.challenge(), "Bearer");
    assert_eq!(reply.body["error"]["code"], -32007);
    for wrong in [
        With::Bearer("nope"),
        With::Bearer("plain-toke"),
        With::Bearer("plain-token2"),
        With::Bearer("PLAIN-TOKEN"),
        With::Header("Authorization", "Basic cGxhaW4tdG9rZW46"),
        With::Header("Authorization", "plain-token"),
        With::Header("X-Api-Key", "plain-token"),
    ] {
        let reply = server.initialize(wrong).await;
        assert_eq!(reply.status, StatusCode::UNAUTHORIZED);
        assert!(
            reply.challenge().starts_with("Bearer"),
            "{}",
            reply.challenge()
        );
        assert!(reply.session.is_none());
    }
    let reply = server.initialize(With::Bearer("nope")).await;
    assert!(
        reply
            .challenge()
            .starts_with("Bearer error=\"invalid_token\""),
        "{}",
        reply.challenge()
    );
    // Other routes are closed too: nothing is served without a credential.
    let reply = server
        .send(server.http.get(server.url()), With::Nothing)
        .await;
    assert_eq!(reply.status, StatusCode::UNAUTHORIZED);

    let identity = server.whoami(With::Bearer("plain-token")).await;
    assert_eq!(identity["subject"], "bearer-token-1");
    assert_eq!(identity["scopes"], json!([]));
    assert_eq!(identity["token_type"], "bearer");
    let identity = server.whoami(With::Bearer("from-the-environment")).await;
    assert_eq!(identity["subject"], "bearer-token-2");
    // The scheme is case-insensitive (RFC 7235); the token is not.
    let identity = server
        .whoami(With::Header("Authorization", "bearer alice-token"))
        .await;
    assert_eq!(identity["subject"], "alice");
    assert_eq!(identity["scopes"], json!(["admin", "read"]));
    assert_eq!(identity["claims"]["team"], "core");
    assert_eq!(identity["claims"]["sub"], "alice");
    let text = identity.to_string();
    assert!(
        !text.contains("alice-token"),
        "the credential leaked: {text}"
    );

    let session = server.session(With::Bearer("bob-token")).await;
    let reply = server
        .call(With::Bearer("bob-token"), &session, "admin")
        .await;
    assert_eq!(reply.body["error"]["code"], -32007, "{}", reply.body);
    let session = server.session(With::Bearer("alice-token")).await;
    let reply = server
        .call(With::Bearer("alice-token"), &session, "admin")
        .await;
    assert_eq!(reply.identity()["subject"], "alice");

    let reply = server.whoami_stateless(With::Bearer("bob-token")).await;
    assert_eq!(reply.identity()["subject"], "bob");

    server
        .assert_sessions_are_bound(With::Bearer("alice-token"), With::Bearer("bob-token"))
        .await;
    // Tokens given without a subject are still distinct callers.
    server
        .assert_sessions_are_bound(
            With::Bearer("plain-token"),
            With::Bearer("from-the-environment"),
        )
        .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn bearer_required_scopes() {
    let server = start(
        json!({"type": "bearer", "requiredScopes": ["read"], "tokens": [
            {"token": "reader", "subject": "r", "scopes": ["read"]},
            {"token": "nobody", "subject": "n"},
        ]}),
    )
    .await;
    let reply = server.initialize(With::Bearer("nobody")).await;
    assert_eq!(reply.status, StatusCode::FORBIDDEN);
    assert_eq!(
        reply.challenge(),
        "Bearer error=\"insufficient_scope\", scope=\"read\""
    );
    assert_eq!(server.whoami(With::Bearer("reader")).await["subject"], "r");
}

#[tokio::test(flavor = "multi_thread")]
async fn api_keys() {
    let server = start(json!({"type": "apiKey", "keys": [
        "key-one",
        {"key": "key-two", "subject": "service-b", "scopes": ["read"]},
    ]}))
    .await;
    let reply = server.initialize(With::Nothing).await;
    assert_eq!(reply.status, StatusCode::UNAUTHORIZED);
    assert_eq!(reply.challenge(), "ApiKey header=\"x-api-key\"");
    let reply = server.initialize(With::Header("X-Api-Key", "wrong")).await;
    assert_eq!(reply.status, StatusCode::UNAUTHORIZED);
    assert!(
        reply
            .challenge()
            .starts_with("ApiKey header=\"x-api-key\", error=\"invalid_token\""),
        "{}",
        reply.challenge()
    );
    // The key is read from the configured header only.
    let reply = server.initialize(With::Bearer("key-one")).await;
    assert_eq!(reply.status, StatusCode::UNAUTHORIZED);

    let identity = server.whoami(With::Header("X-Api-Key", "key-one")).await;
    assert_eq!(identity["subject"], "api-key-1");
    assert_eq!(identity["token_type"], "apiKey");
    let identity = server
        .whoami(With::Header("x-api-key", "ApiKey key-two"))
        .await;
    assert_eq!(identity["subject"], "service-b");
    assert_eq!(identity["scopes"], json!(["read"]));
    server
        .assert_sessions_are_bound(
            With::Header("X-Api-Key", "key-one"),
            With::Header("X-Api-Key", "key-two"),
        )
        .await;

    // A custom header, snake_case mode name as Python users may write it.
    let server = start(json!({"type": "api_key", "header": "X-Service-Key", "keys": ["k"]})).await;
    let reply = server.initialize(With::Header("X-Api-Key", "k")).await;
    assert_eq!(reply.status, StatusCode::UNAUTHORIZED);
    assert_eq!(reply.challenge(), "ApiKey header=\"x-service-key\"");
    let identity = server.whoami(With::Header("X-Service-Key", "k")).await;
    assert_eq!(identity["subject"], "api-key-1");
}

#[tokio::test(flavor = "multi_thread")]
async fn jwt_with_a_shared_secret() {
    let good = Signer::hmac("a-shared-secret-of-reasonable-length");
    let stranger = Signer::hmac("another-secret-entirely");
    let server = start(jwt_spec(
        json!({"secret": "a-shared-secret-of-reasonable-length"}),
    ))
    .await;
    assert_jwt_matrix(&server, &good, &stranger).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn jwt_with_an_rsa_public_key() {
    let (good, stranger) = (Signer::rsa("a"), Signer::rsa("b"));
    let server = start(jwt_spec(json!({"publicKeyPem": good.public_pem}))).await;
    assert_jwt_matrix(&server, &good, &stranger).await;
    // The right key type with an algorithm the server does not accept.
    let server = start(jwt_spec(
        json!({"public_key_pem": good.public_pem, "algorithms": ["RS512"]}),
    ))
    .await;
    let reply = server
        .initialize(With::Bearer(&good.sign(claims("alice", "read"))))
        .await;
    assert_eq!(reply.status, StatusCode::UNAUTHORIZED);
}

#[tokio::test(flavor = "multi_thread")]
async fn jwt_with_an_ec_public_key() {
    let (good, stranger) = (Signer::ec("a"), Signer::ec("b"));
    let server = start(jwt_spec(json!({"publicKeyPem": good.public_pem}))).await;
    assert_jwt_matrix(&server, &good, &stranger).await;
    let server = start(jwt_spec(
        json!({"publicKeyPem": good.public_pem, "algorithms": ["ES256"]}),
    ))
    .await;
    let token = good.sign(claims("alice", "read"));
    assert_eq!(
        server.whoami(With::Bearer(&token)).await["subject"],
        "alice"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn jwt_with_jwks() {
    let (rsa, ec, stranger) = (
        Signer::rsa("rsa-1"),
        Signer::ec("ec-1"),
        Signer::rsa("rsa-2"),
    );
    let jwks = serve_jwks(&[&rsa, &ec]).await;
    let server = start(jwt_spec(json!({"jwksUrl": jwks}))).await;
    assert_jwt_matrix(&server, &rsa, &stranger).await;
    assert_jwt_matrix(&server, &ec, &stranger).await;

    // `algorithms` narrows what the key set may be used with.
    let server = start(jwt_spec(json!({"jwks_url": jwks, "algorithms": ["RS256"]}))).await;
    let token = rsa.sign(claims("alice", "read"));
    assert_eq!(
        server.whoami(With::Bearer(&token)).await["subject"],
        "alice"
    );
    let reply = server
        .initialize(With::Bearer(&ec.sign(claims("alice", "read"))))
        .await;
    assert_eq!(reply.status, StatusCode::UNAUTHORIZED);
}

#[tokio::test(flavor = "multi_thread")]
async fn oauth_protected_resource() {
    let (good, stranger) = (Signer::rsa("as-1"), Signer::rsa("as-2"));
    let jwks = serve_jwks(&[&good]).await;
    // No `resource`: on loopback it is the URL the server listens on.
    let server = start(json!({"type": "oauth", "issuer": ISSUER, "jwksUrl": jwks,
        "authorizationServers": [ISSUER], "requiredScopes": ["read"],
        "toolScopes": {"admin": ["admin"]}}))
    .await;
    let resource = server.url();
    let metadata_url = format!(
        "http://{}/.well-known/oauth-protected-resource/mcp",
        server.address
    );
    let claims = |subject: &str, scope: &str| with(claims(subject, scope), "aud", json!(resource));

    // RFC 9728 metadata, served without a credential.
    let reply = server
        .send(server.http.get(&metadata_url), With::Nothing)
        .await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    assert_eq!(
        reply.body,
        json!({"resource": resource, "authorization_servers": [ISSUER],
            "scopes_supported": ["admin", "read"], "bearer_methods_supported": ["header"]})
    );

    // No token: the challenge tells the client where the metadata is.
    let reply = server.initialize(With::Nothing).await;
    assert_eq!(reply.status, StatusCode::UNAUTHORIZED);
    assert_eq!(
        reply.challenge(),
        format!("Bearer resource_metadata=\"{metadata_url}\"")
    );

    let invalid = format!("Bearer resource_metadata=\"{metadata_url}\", error=\"invalid_token\"");
    let refused = async |token: String, why: &str| {
        let reply = server.initialize(With::Bearer(&token)).await;
        assert_eq!(reply.status, StatusCode::UNAUTHORIZED, "{why}");
        assert!(
            reply.challenge().starts_with(&invalid),
            "{why}: {}",
            reply.challenge()
        );
        assert!(reply.session.is_none(), "{why}: a session was created");
    };
    refused("not-a-jwt".into(), "garbage").await;
    refused(stranger.sign(claims("eve", "read")), "wrong key").await;
    let expired = with(claims("alice", "read"), "exp", json!(now() - 3600));
    refused(good.sign(expired), "expired").await;
    // A token issued for another resource must not be accepted (RFC 8707).
    let other = with(claims("alice", "read"), "aud", json!(AUDIENCE));
    refused(good.sign(other), "wrong audience").await;
    refused(
        good.sign(without(claims("alice", "read"), "aud")),
        "no audience",
    )
    .await;
    let issuer = with(
        claims("alice", "read"),
        "iss",
        json!("https://evil.example"),
    );
    refused(good.sign(issuer), "wrong issuer").await;
    refused(
        good.sign(without(claims("alice", "read"), "iss")),
        "no issuer",
    )
    .await;

    let reply = server
        .initialize(With::Bearer(&good.sign(claims("alice", "other"))))
        .await;
    assert_eq!(reply.status, StatusCode::FORBIDDEN);
    assert_eq!(
        reply.challenge(),
        format!(
            "Bearer resource_metadata=\"{metadata_url}\", error=\"insufficient_scope\", \
             scope=\"read\""
        )
    );

    let token = good.sign(claims("alice", "read"));
    let identity = server.whoami(With::Bearer(&token)).await;
    assert_eq!(identity["subject"], "alice");
    assert_eq!(identity["scopes"], json!(["read"]));
    assert_eq!(identity["token_type"], "oauth");
    assert_eq!(identity["claims"]["aud"], json!(resource));

    let session = server.session(With::Bearer(&token)).await;
    let reply = server.call(With::Bearer(&token), &session, "admin").await;
    assert_eq!(reply.body["error"]["code"], -32007, "{}", reply.body);
    let admin = good.sign(claims("alice", "read admin"));
    let reply = server.call(With::Bearer(&admin), &session, "admin").await;
    assert_eq!(reply.identity()["subject"], "alice");

    let reply = server.whoami_stateless(With::Bearer(&token)).await;
    assert_eq!(reply.identity()["subject"], "alice");

    let bob = good.sign(claims("bob", "read"));
    server
        .assert_sessions_are_bound(With::Bearer(&token), With::Bearer(&bob))
        .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn oauth_with_an_explicit_resource() {
    let good = Signer::ec("as-1");
    let server = start(
        json!({"type": "oauth", "resource": "https://mcp.example/mcp",
        "authorization_servers": ["https://issuer.example"],
        "scopes_supported": ["mcp:tools"], "resource_documentation": "https://docs.example",
        "publicKeyPem": good.public_pem}),
    )
    .await;
    let reply = server.initialize(With::Nothing).await;
    assert_eq!(
        reply.challenge(),
        "Bearer resource_metadata=\"https://mcp.example/.well-known/oauth-protected-resource/mcp\""
    );
    let url = format!(
        "http://{}/.well-known/oauth-protected-resource/mcp",
        server.address
    );
    let reply = server.send(server.http.get(url), With::Nothing).await;
    assert_eq!(
        reply.body,
        json!({"resource": "https://mcp.example/mcp",
            "authorization_servers": ["https://issuer.example"],
            "scopes_supported": ["mcp:tools"], "bearer_methods_supported": ["header"],
            "resource_documentation": "https://docs.example"})
    );
    let identity = server
        .whoami(With::Bearer(&good.sign(claims("alice", ""))))
        .await;
    assert_eq!(identity["subject"], "alice");
}

#[tokio::test(flavor = "multi_thread")]
async fn mistakes_in_the_spec_are_errors() {
    let key = Signer::ec("k");
    let cases = [
        (json!({"type": "magic"}), "unknown variant"),
        (
            json!({"type": "bearer", "tokens": []}),
            "at least one bearer token",
        ),
        (json!({"type": "bearer", "tokens": [""]}), "is empty"),
        (json!({"type": "bearer"}), "tokens"),
        (
            json!({"type": "bearer", "tokens": [{"env": "TOWER_MCP_AUTH_TEST_UNSET"}]}),
            "TOWER_MCP_AUTH_TEST_UNSET is not set",
        ),
        (
            json!({"type": "bearer", "tokens": ["t"], "token": "t"}),
            "unknown field",
        ),
        (
            json!({"type": "bearer", "tokens": [{"token": "t", "scopes": ["a b"]}]}),
            "one non-empty word",
        ),
        (
            json!({"type": "apiKey", "header": "bad header", "keys": ["k"]}),
            "header",
        ),
        (json!({"type": "jwt"}), "exactly one of"),
        (
            json!({"type": "jwt", "secret": "s", "publicKeyPem": key.public_pem}),
            "exactly one of",
        ),
        // A misspelt check must not be silently dropped.
        (
            json!({"type": "jwt", "secret": "s", "audiance": "x"}),
            "unknown field",
        ),
        (
            json!({"type": "jwt", "secret": "s", "algorithms": ["RS256"]}),
            "cannot be used",
        ),
        (
            json!({"type": "jwt", "secret": "s", "algorithms": ["none"]}),
            "unknown algorithm",
        ),
        (
            json!({"type": "jwt", "publicKeyPem": "not a key"}),
            "not an RSA or EC public key",
        ),
        (
            json!({"type": "jwt", "publicKeyPem": key.public_pem, "algorithms": ["RS256"]}),
            "publicKeyPem",
        ),
        (
            json!({"type": "jwt", "secret": "s", "resource": "https://x.example"}),
            "oauth",
        ),
        (
            json!({"type": "oauth", "secret": "s", "resource": "https://x.example"}),
            "authorization server",
        ),
        (
            json!({"type": "oauth", "secret": "s", "resource": "not a url",
                "authorizationServers": [ISSUER]}),
            "resource",
        ),
        (
            json!({"type": "oauth", "secret": "s", "resource": "https://x.example",
                "audience": "something-else", "authorizationServers": [ISSUER]}),
            "audience",
        ),
    ];
    for (auth, expected) in cases {
        let shown = auth.to_string();
        let error = match spec(auth) {
            Err(error) => error.to_string(),
            Ok(spec) => match Server::build(spec, Arc::new(WhoAmI)) {
                Err(error) => error.to_string(),
                Ok(_) => panic!("{shown} was accepted"),
            },
        };
        assert!(
            error.to_lowercase().contains(&expected.to_lowercase()),
            "{shown}: {error}"
        );
    }

    // A key set that cannot be fetched stops the server; it does not serve
    // without authentication.
    let error = try_start(json!({"type": "jwt", "jwksUrl": "http://127.0.0.1:9/jwks.json"}))
        .await
        .err()
        .expect("the server must not start");
    assert!(error.contains("jwksUrl"), "{error}");

    // On a public interface the resource cannot be guessed.
    let spec: ServerSpec = serde_json::from_value(json!({"name": "x", "http": {
        "host": "0.0.0.0", "auth": {"type": "oauth", "secret": "s",
            "authorizationServers": [ISSUER]}}}))
    .unwrap();
    let error = Server::build(spec, Arc::new(WhoAmI)).err().unwrap();
    assert!(
        error.to_string().contains("resource is required"),
        "{error}"
    );
}

#[test]
fn secrets_are_not_shown_by_debug() {
    let spec = spec(json!({"type": "bearer", "tokens": ["hunter2-token",
        {"token": "second-secret", "subject": "a"}]}))
    .unwrap();
    let shown = format!("{spec:?}");
    assert!(!shown.contains("hunter2-token"), "{shown}");
    assert!(!shown.contains("second-secret"), "{shown}");
}
