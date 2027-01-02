//! Authentication for the HTTP transport, driven by `http.auth` in the spec.
//!
//! The engine does the work: its JWT and JWKS validators check tokens, its
//! OAuth support serves Protected Resource Metadata and writes the
//! challenges, its scope policy guards operations, and the validated
//! [`TokenClaims`] it bridges into each request bind sessions and tasks to the
//! caller. This module only turns the declarative [`AuthSpec`] into that
//! configuration. See `bindings/core/AUTH.md` for the user-facing description.

use std::collections::BTreeMap;
use std::sync::Arc;

use axum::extract::Request;
use axum::http::{HeaderName, HeaderValue, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use jsonwebtoken::{Algorithm, AlgorithmFamily};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use tower_mcp::oauth::{
    JwksValidator, JwtValidator, OAuthError, OAuthLayer, ProtectedResourceMetadata,
    ScopeEnforcementLayer, ScopePolicy, ScopeRequirement, TokenClaims, TokenValidator,
};
use tower_mcp::{HttpTransport, RequestContext};

use crate::compat::UnknownToolLayer;
use crate::{BuildError, HttpSpec, bad};

/// A secret: the value itself, or `{"env": "NAME"}` to read it from the
/// environment when the server starts, so it need not sit in code.
#[derive(Clone, Deserialize)]
#[serde(untagged)]
pub enum Secret {
    /// The value.
    Plain(String),
    /// Read the value from an environment variable.
    Env(EnvRef),
}

/// `{"env": "NAME"}`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EnvRef {
    /// Name of the environment variable.
    pub env: String,
}

// The spec is `Debug`; a secret must not end up in a log line through it.
impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Secret::Plain(_) => f.write_str("<redacted>"),
            Secret::Env(EnvRef { env }) => write!(f, "<env {env}>"),
        }
    }
}

impl Secret {
    fn resolve(&self, what: &str) -> Result<String, BuildError> {
        let value = match self {
            Secret::Plain(value) => value.clone(),
            Secret::Env(EnvRef { env }) => std::env::var(env).map_err(|_| {
                bad(format!(
                    "auth: {what}: environment variable {env} is not set"
                ))
            })?,
        };
        if value.trim().is_empty() {
            return Err(bad(format!("auth: {what} is empty")));
        }
        Ok(value)
    }
}

/// One accepted static credential: just the secret, or the secret together
/// with the identity handlers see for it.
#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub enum CredentialSpec {
    /// The credential alone. Its subject is `bearer-token-N` or `api-key-N`
    /// (its 1-based position in the list), so sessions are still bound to it.
    Secret(Secret),
    /// The credential with an identity.
    Identity(IdentitySpec),
}

/// A static credential with the identity it stands for.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct IdentitySpec {
    /// The credential (`token`, or `key` in `apiKey` mode).
    #[serde(alias = "key")]
    pub token: Secret,
    /// Who the credential belongs to; `ctx.auth.subject`, and the principal
    /// its sessions and tasks are bound to.
    #[serde(default)]
    pub subject: Option<String>,
    /// Scopes the credential grants.
    #[serde(default)]
    pub scopes: Vec<String>,
    /// Extra claims handlers can read from `ctx.auth.claims`.
    #[serde(default)]
    pub claims: Map<String, Value>,
}

/// `http.auth`: who may call the server. Absent means no authentication.
///
/// Every mode answers a request without an acceptable credential with `401`
/// and a `WWW-Authenticate` challenge before any handler runs, makes the
/// caller's identity available to handlers (`ctx.auth`), and binds each
/// session to the subject that opened it.
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum AuthSpec {
    /// `{"type": "bearer", "tokens": [...]}`: a fixed set of bearer tokens in
    /// `Authorization: Bearer <token>`.
    Bearer(BearerSpec),
    /// `{"type": "apiKey", "header": "X-Api-Key", "keys": [...]}`: a fixed set
    /// of API keys in a header of your choice.
    #[serde(alias = "api_key", alias = "apikey")]
    ApiKey(ApiKeySpec),
    /// `{"type": "jwt", ...}`: JWT bearer tokens checked against a key you
    /// give (`jwksUrl`, `publicKeyPem` or `secret`).
    Jwt(JwtSpec),
    /// `{"type": "oauth", ...}`: an OAuth 2.1 protected resource as the MCP
    /// authorization spec describes it: the `jwt` checks, plus RFC 9728
    /// metadata at `/.well-known/oauth-protected-resource` and challenges
    /// that point clients to it.
    #[serde(alias = "oauth2")]
    Oauth(JwtSpec),
}

/// Static bearer tokens.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BearerSpec {
    /// Accepted tokens: strings, `{"env": "NAME"}`, or
    /// `{"token": ..., "subject": ..., "scopes": [...], "claims": {...}}`.
    pub tokens: Vec<CredentialSpec>,
    /// Scopes every request needs; a token without them gets `403`.
    #[serde(default, alias = "required_scopes")]
    pub required_scopes: Vec<String>,
    /// Scopes needed to call particular tools, by tool name.
    #[serde(default, alias = "tool_scopes")]
    pub tool_scopes: BTreeMap<String, Vec<String>>,
}

fn default_api_key_header() -> String {
    "X-Api-Key".to_string()
}

/// Static API keys.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ApiKeySpec {
    /// Header the key arrives in. The value may be the bare key or
    /// `ApiKey <key>` / `Bearer <key>`.
    #[serde(default = "default_api_key_header")]
    pub header: String,
    /// Accepted keys, in the same forms as bearer `tokens` (with `key` in
    /// place of `token`).
    pub keys: Vec<CredentialSpec>,
    /// Scopes every request needs; a key without them gets `403`.
    #[serde(default, alias = "required_scopes")]
    pub required_scopes: Vec<String>,
    /// Scopes needed to call particular tools, by tool name.
    #[serde(default, alias = "tool_scopes")]
    pub tool_scopes: BTreeMap<String, Vec<String>>,
}

/// JWT validation, and for `"type": "oauth"` the protected-resource fields.
///
/// Give exactly one key source: `jwksUrl`, `publicKeyPem` or `secret`.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct JwtSpec {
    /// Required `iss` claim.
    #[serde(default)]
    pub issuer: Option<String>,
    /// Required `aud` claim. In `oauth` mode the audience is always
    /// `resource` (RFC 8707), so leave this out there.
    #[serde(default)]
    pub audience: Option<String>,
    /// JWKS endpoint of the authorization server. Keys are fetched when the
    /// server starts, cached, and refreshed when they expire or an unknown
    /// `kid` shows up.
    #[serde(default, alias = "jwks_url", alias = "jwksUri", alias = "jwks_uri")]
    pub jwks_url: Option<String>,
    /// PEM public key (RSA or EC) the tokens are signed with.
    #[serde(default, alias = "public_key_pem", alias = "publicKey")]
    pub public_key_pem: Option<Secret>,
    /// Shared HMAC secret the tokens are signed with.
    #[serde(default)]
    pub secret: Option<Secret>,
    /// Accepted signing algorithms (`RS256`, `ES256`, `HS256`, ...). Default:
    /// `HS256` for `secret`, `RS256` or `ES256` for `publicKeyPem` by key
    /// type, and whatever each key declares for `jwksUrl`.
    #[serde(default)]
    pub algorithms: Vec<String>,
    /// Scopes every request needs; a token without them gets `403` with
    /// `error="insufficient_scope"`.
    #[serde(default, alias = "required_scopes")]
    pub required_scopes: Vec<String>,
    /// Scopes needed to call particular tools, by tool name, on top of
    /// `requiredScopes`.
    #[serde(default, alias = "tool_scopes")]
    pub tool_scopes: BTreeMap<String, Vec<String>>,
    /// `oauth` only: the URL clients use to reach this server, for example
    /// `https://mcp.example.com/mcp`. Tokens must carry it as audience. May
    /// be left out when listening on loopback; it is then
    /// `http://<host>:<port><path>`.
    #[serde(default)]
    pub resource: Option<String>,
    /// `oauth` only, required: issuer URLs of the authorization servers that
    /// issue tokens for this server.
    #[serde(default, alias = "authorization_servers")]
    pub authorization_servers: Vec<String>,
    /// `oauth` only: scopes to advertise in the metadata. Defaults to the
    /// scopes named in `requiredScopes` and `toolScopes`.
    #[serde(default, alias = "scopes_supported")]
    pub scopes_supported: Vec<String>,
    /// `oauth` only: URL of human-readable documentation, for the metadata.
    #[serde(default, alias = "resource_documentation")]
    pub resource_documentation: Option<String>,
}

/// Which `http.auth` mode authenticated a request; `ctx.auth.token_type`.
#[derive(Debug, Clone, Copy)]
pub struct AuthKind(pub &'static str);

/// The `auth` context operation: the caller's identity, or `null` when the
/// server has no authentication (or the transport is stdio).
pub(crate) fn identity(ctx: &RequestContext) -> Value {
    let Some(claims) = ctx.extension::<TokenClaims>() else {
        return Value::Null;
    };
    let mut scopes: Vec<String> = claims.scopes().into_iter().collect();
    scopes.sort();
    json!({
        "subject": claims.sub,
        "client_id": claims.client_id,
        "scopes": scopes,
        "claims": serde_json::to_value(claims).unwrap_or(Value::Null),
        "token_type": ctx.extension::<AuthKind>().map(|kind| kind.0),
    })
}

fn digest(value: &[u8]) -> [u8; 32] {
    let mut out = [0u8; 32];
    out.copy_from_slice(aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, value).as_ref());
    out
}

/// A fixed set of credentials. Only digests are kept, and every comparison is
/// constant-time over the whole set, so neither the length of a secret nor
/// which entry came close shows in the response time.
#[derive(Clone)]
struct StaticCredentials {
    entries: Arc<Vec<([u8; 32], TokenClaims)>>,
}

const RESERVED_CLAIMS: [&str; 6] = ["sub", "iss", "aud", "exp", "scope", "client_id"];

impl StaticCredentials {
    fn new(list: &[CredentialSpec], noun: &str) -> Result<Self, BuildError> {
        if list.is_empty() {
            return Err(bad(format!("auth: at least one {noun} is required")));
        }
        let mut entries = Vec::with_capacity(list.len());
        for (index, entry) in list.iter().enumerate() {
            let position = index + 1;
            let default_subject = format!("{}-{position}", noun.replace(' ', "-"));
            let (secret, subject, scopes, extra) = match entry {
                CredentialSpec::Secret(secret) => (secret, default_subject, &[][..], None),
                CredentialSpec::Identity(identity) => (
                    &identity.token,
                    identity.subject.clone().unwrap_or(default_subject),
                    identity.scopes.as_slice(),
                    Some(&identity.claims),
                ),
            };
            if subject.trim().is_empty() {
                return Err(bad(format!("auth: {noun} {position}: subject is empty")));
            }
            if let Some(scope) = scopes.iter().find(|s| s.is_empty() || s.contains(' ')) {
                return Err(bad(format!(
                    "auth: {noun} {position}: scope {scope:?} must be one non-empty word"
                )));
            }
            let value = secret.resolve(&format!("{noun} {position}"))?;
            let mut claims = TokenClaims {
                sub: Some(subject),
                iss: None,
                aud: None,
                exp: None,
                scope: (!scopes.is_empty()).then(|| scopes.join(" ")),
                client_id: None,
                extra: Default::default(),
            };
            for (name, value) in extra.into_iter().flatten() {
                // The identity fields above are the only source of these.
                if !RESERVED_CLAIMS.contains(&name.as_str()) {
                    claims.extra.insert(name.clone(), value.clone());
                }
            }
            entries.push((digest(value.as_bytes()), claims));
        }
        Ok(Self {
            entries: Arc::new(entries),
        })
    }

    fn lookup(&self, presented: &str) -> Option<TokenClaims> {
        let presented = digest(presented.as_bytes());
        let mut found = None;
        // No early exit: the time taken does not depend on which entry matches.
        for (expected, claims) in self.entries.iter() {
            if aws_lc_rs::constant_time::verify_slices_are_equal(expected, &presented).is_ok() {
                found = Some(claims);
            }
        }
        found.cloned()
    }
}

/// The engine's JWT validators, plus the checks they leave to the caller.
#[derive(Clone)]
struct JwtCheck {
    keys: JwtKeys,
    issuer: Option<Arc<str>>,
    audience: Option<Arc<str>>,
    /// Allowed `alg` values for JWKS keys; empty accepts each key's own.
    algorithms: Arc<[Algorithm]>,
}

#[derive(Clone)]
enum JwtKeys {
    Static(JwtValidator),
    Jwks(JwksValidator),
}

impl JwtCheck {
    async fn validate(&self, token: &str) -> Result<TokenClaims, OAuthError> {
        let claims = match &self.keys {
            JwtKeys::Static(validator) => validator.validate_token(token).await?,
            JwtKeys::Jwks(validator) => {
                if !self.algorithms.is_empty() {
                    let header =
                        jsonwebtoken::decode_header(token).map_err(|e| invalid(e.to_string()))?;
                    if !self.algorithms.contains(&header.alg) {
                        return Err(invalid("the token's signing algorithm is not accepted"));
                    }
                }
                validator.validate_token(token).await?
            }
        };
        // The engine's validators compare `iss` and `aud` only when the token
        // carries them (a token without the claim passes), so a configured
        // issuer or audience is required here.
        if let Some(issuer) = &self.issuer
            && claims.iss.as_deref() != Some(&**issuer)
        {
            return Err(invalid("the token issuer does not match"));
        }
        if let Some(audience) = &self.audience
            && !claims.audience_matches(audience)
        {
            return Err(OAuthError::InvalidAudience);
        }
        Ok(claims)
    }
}

fn invalid(description: impl Into<String>) -> OAuthError {
    OAuthError::InvalidToken {
        description: description.into(),
    }
}

/// What checks a presented credential, for every mode.
#[derive(Clone)]
enum Verifier {
    Static(StaticCredentials),
    Jwt(JwtCheck),
}

impl TokenValidator for Verifier {
    async fn validate_token(&self, token: &str) -> Result<TokenClaims, OAuthError> {
        match self {
            Verifier::Static(credentials) => credentials
                .lookup(token)
                .ok_or_else(|| invalid("The credential is not valid")),
            Verifier::Jwt(check) => check.validate(token).await,
        }
    }
}

fn algorithms(spec: &JwtSpec) -> Result<Vec<Algorithm>, BuildError> {
    spec.algorithms
        .iter()
        .map(|name| {
            name.parse::<Algorithm>()
                .map_err(|_| bad(format!("auth: algorithms: unknown algorithm {name}")))
        })
        .collect()
}

fn same_family(
    algorithms: &[Algorithm],
    family: AlgorithmFamily,
    key: &str,
) -> Result<(), BuildError> {
    match algorithms.iter().find(|alg| alg.family() != family) {
        Some(alg) => Err(bad(format!(
            "auth: algorithms: {alg:?} cannot be used with {key}"
        ))),
        None => Ok(()),
    }
}

/// The validator for a key given in the spec itself (`secret` or
/// `publicKeyPem`); `None` when the keys come from `jwksUrl`.
fn static_keys(
    spec: &JwtSpec,
    algorithms: &[Algorithm],
    audience: Option<&str>,
) -> Result<Option<JwtValidator>, BuildError> {
    let sources = usize::from(spec.jwks_url.is_some())
        + usize::from(spec.public_key_pem.is_some())
        + usize::from(spec.secret.is_some());
    if sources != 1 {
        return Err(bad(
            "auth: give exactly one of jwksUrl, publicKeyPem and secret",
        ));
    }
    let mut validator = if let Some(secret) = &spec.secret {
        same_family(algorithms, AlgorithmFamily::Hmac, "secret")?;
        JwtValidator::from_secret(secret.resolve("secret")?.as_bytes())
            .map_err(|e| bad(format!("auth: secret: {e}")))?
    } else if let Some(pem) = &spec.public_key_pem {
        let pem = pem.resolve("publicKeyPem")?;
        let family = match algorithms.first().map(|alg| alg.family()) {
            Some(AlgorithmFamily::Hmac) => {
                return Err(bad(
                    "auth: algorithms: an HMAC algorithm needs `secret`, not publicKeyPem",
                ));
            }
            // The engine's `JwtValidator` has constructors for RSA and EC
            // keys only (see ENGINE_PROPOSALS.md).
            Some(AlgorithmFamily::Ed) => {
                return Err(bad(
                    "auth: publicKeyPem: EdDSA keys are supported through jwksUrl only",
                ));
            }
            family => family,
        };
        let rsa = || JwtValidator::from_rsa_pem(pem.as_bytes());
        let ec = || JwtValidator::from_ec_pem(pem.as_bytes());
        let (validator, family) = match family {
            Some(AlgorithmFamily::Rsa) => (rsa(), AlgorithmFamily::Rsa),
            Some(AlgorithmFamily::Ec) => (ec(), AlgorithmFamily::Ec),
            _ => match rsa() {
                Ok(validator) => (Ok(validator), AlgorithmFamily::Rsa),
                Err(_) => (ec(), AlgorithmFamily::Ec),
            },
        };
        let validator = validator.map_err(|e| {
            bad(format!(
                "auth: publicKeyPem is not an RSA or EC public key in PEM form: {e}"
            ))
        })?;
        same_family(algorithms, family, "this publicKeyPem")?;
        validator
    } else {
        return Ok(None);
    };
    if !algorithms.is_empty() {
        validator = validator.algorithms(algorithms.to_vec());
    }
    if let Some(issuer) = &spec.issuer {
        validator = validator.expected_issuer(issuer);
    }
    if let Some(audience) = audience {
        validator = validator.expected_audience(audience);
    }
    Ok(Some(validator))
}

async fn jwt_check(spec: &JwtSpec, audience: Option<&str>) -> Result<JwtCheck, BuildError> {
    let algorithms = algorithms(spec)?;
    let mut jwks_algorithms = Vec::new();
    let keys = match static_keys(spec, &algorithms, audience)? {
        Some(validator) => JwtKeys::Static(validator),
        None => {
            let url = spec.jwks_url.as_deref().expect("one key source is set");
            let mut builder = JwksValidator::builder(url);
            if let Some(issuer) = &spec.issuer {
                builder = builder.expected_issuer(issuer);
            }
            if let Some(audience) = audience {
                builder = builder.expected_audience(audience);
            }
            jwks_algorithms = algorithms;
            JwtKeys::Jwks(
                builder
                    .build()
                    .await
                    .map_err(|e| bad(format!("auth: jwksUrl {url}: {e}")))?,
            )
        }
    };
    Ok(JwtCheck {
        keys,
        issuer: spec.issuer.as_deref().map(Arc::from),
        audience: audience.map(Arc::from),
        algorithms: jwks_algorithms.into(),
    })
}

fn scope_policy(
    required: &[String],
    tools: &BTreeMap<String, Vec<String>>,
) -> Result<ScopePolicy, BuildError> {
    let check = |scopes: &[String]| match scopes.iter().find(|s| s.is_empty() || s.contains(' ')) {
        Some(scope) => Err(bad(format!(
            "auth: scope {scope:?} must be one non-empty word"
        ))),
        None => Ok(()),
    };
    check(required)?;
    let mut policy = ScopePolicy::new().default_scopes(ScopeRequirement::all(required));
    for (tool, scopes) in tools {
        check(scopes)?;
        policy = policy.tool_scopes(tool, ScopeRequirement::all(scopes));
    }
    Ok(policy)
}

/// Where a credential is read from, and how the challenge names it.
#[derive(Clone)]
enum Carrier {
    /// `Authorization: Bearer <token>`.
    Bearer,
    /// A bare key, `ApiKey <key>` or `Bearer <key>` in the named header.
    ApiKey(HeaderName),
}

/// The check in front of the transport for the modes without OAuth metadata.
///
/// `tower_mcp::oauth::OAuthLayer` cannot be used for them: it needs a
/// protected resource, reads only `Authorization: Bearer`, and always demands
/// the resource as audience. This does the same steps with the same engine
/// parts (validator, scope policy, challenge text) and nothing else.
#[derive(Clone)]
struct Guard {
    verifier: Verifier,
    policy: ScopePolicy,
    carrier: Carrier,
    kind: AuthKind,
}

impl Guard {
    async fn check(&self, mut request: Request, next: Next) -> Response {
        let presented = match &self.carrier {
            Carrier::Bearer => request
                .headers()
                .get(header::AUTHORIZATION)
                .and_then(|value| value.to_str().ok())
                .and_then(tower_mcp::auth::extract_bearer_token),
            Carrier::ApiKey(name) => request
                .headers()
                .get(name)
                .and_then(|value| value.to_str().ok())
                .and_then(tower_mcp::auth::extract_api_key),
        }
        .filter(|credential| !credential.is_empty())
        .map(str::to_owned);
        let Some(presented) = presented else {
            return self.refuse(&OAuthError::MissingToken);
        };
        let claims = match self.verifier.validate_token(&presented).await {
            Ok(claims) => claims,
            Err(error) => return self.refuse(&error),
        };
        if let Err(error) = self.policy.check_default(&claims) {
            return self.refuse(&error);
        }
        request.extensions_mut().insert(claims);
        request.extensions_mut().insert(self.kind);
        next.run(request).await
    }

    fn refuse(&self, error: &OAuthError) -> Response {
        let status = match error.status_code() {
            403 => StatusCode::FORBIDDEN,
            _ => StatusCode::UNAUTHORIZED,
        };
        // RFC 6750 section 3 text from the engine; an API key is not a
        // bearer token, so its challenge names its own scheme and header.
        let bearer = error.www_authenticate(None);
        let challenge = match &self.carrier {
            Carrier::Bearer => bearer,
            Carrier::ApiKey(name) => {
                let rest = bearer.strip_prefix("Bearer").unwrap_or_default().trim();
                let separator = if rest.is_empty() { "" } else { ", " };
                format!("ApiKey header=\"{name}\"{separator}{rest}")
            }
        };
        let body = json!({
            "jsonrpc": "2.0",
            "error": {
                "code": tower_mcp::McpErrorCode::Forbidden.code(),
                "message": error.to_string(),
            },
            "id": null,
        });
        let mut response = (status, axum::Json(body)).into_response();
        response.headers_mut().insert(
            header::WWW_AUTHENTICATE,
            HeaderValue::from_str(&challenge).unwrap_or(HeaderValue::from_static("Bearer")),
        );
        response
    }
}

fn is_loopback(host: &str) -> bool {
    host == "localhost"
        || host
            .trim_matches(['[', ']'])
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
}

fn metadata(
    spec: &JwtSpec,
    http: &HttpSpec,
    listener: &tokio::net::TcpListener,
) -> Result<ProtectedResourceMetadata, BuildError> {
    match &spec.resource {
        Some(resource) => metadata_for(spec, resource.clone()),
        None => {
            // `validate` has refused a missing resource on a public interface.
            let address = listener.local_addr().map_err(bad)?;
            metadata_for(spec, format!("http://{address}{}", http.path))
        }
    }
}

fn metadata_for(spec: &JwtSpec, resource: String) -> Result<ProtectedResourceMetadata, BuildError> {
    if spec.audience.as_deref().is_some_and(|a| a != resource) {
        return Err(bad(
            "auth: in oauth mode the token audience is `resource`; remove `audience`, or use \
             \"type\": \"jwt\" for tokens issued for a different audience",
        ));
    }
    let mut metadata = ProtectedResourceMetadata::new(resource);
    for server in &spec.authorization_servers {
        metadata = metadata.authorization_server(server);
    }
    let mut scopes = spec.scopes_supported.clone();
    if scopes.is_empty() {
        scopes.extend(spec.required_scopes.iter().cloned());
        scopes.extend(spec.tool_scopes.values().flatten().cloned());
        scopes.sort();
        scopes.dedup();
    }
    for scope in scopes {
        metadata = metadata.scope(scope);
    }
    if let Some(url) = &spec.resource_documentation {
        metadata = metadata.resource_documentation(url);
    }
    metadata.validate().map_err(|e| bad(format!("auth: {e}")))?;
    Ok(metadata)
}

fn jwt_only(spec: &JwtSpec) -> Result<(), BuildError> {
    let stray = [
        ("resource", spec.resource.is_some()),
        (
            "authorizationServers",
            !spec.authorization_servers.is_empty(),
        ),
        ("scopesSupported", !spec.scopes_supported.is_empty()),
        (
            "resourceDocumentation",
            spec.resource_documentation.is_some(),
        ),
    ];
    match stray.iter().find(|(_, set)| *set) {
        Some((name, _)) => Err(bad(format!(
            "auth: {name} belongs to \"type\": \"oauth\"; \"type\": \"jwt\" serves no metadata"
        ))),
        None => Ok(()),
    }
}

/// Check `http.auth` as far as it can be checked before the listener exists,
/// so a mistake is an error from building the server and not a server that
/// stops when it starts to serve. Left for serving: fetching `jwksUrl`, and a
/// `resource` derived from the bound address.
pub(crate) fn validate(http: &HttpSpec) -> Result<(), BuildError> {
    let jwt = |spec: &JwtSpec| {
        static_keys(spec, &algorithms(spec)?, None)?;
        scope_policy(&spec.required_scopes, &spec.tool_scopes).map(drop)
    };
    match &http.auth {
        None => Ok(()),
        Some(AuthSpec::Bearer(spec)) => {
            StaticCredentials::new(&spec.tokens, "bearer token")?;
            scope_policy(&spec.required_scopes, &spec.tool_scopes).map(drop)
        }
        Some(AuthSpec::ApiKey(spec)) => {
            StaticCredentials::new(&spec.keys, "api key")?;
            HeaderName::try_from(spec.header.as_str())
                .map_err(|e| bad(format!("auth: header {}: {e}", spec.header)))?;
            scope_policy(&spec.required_scopes, &spec.tool_scopes).map(drop)
        }
        Some(AuthSpec::Jwt(spec)) => {
            jwt_only(spec)?;
            jwt(spec)
        }
        Some(AuthSpec::Oauth(spec)) => {
            if spec.resource.is_none() && !is_loopback(&http.host) {
                return Err(bad(
                    "auth: resource is required: the URL clients use to reach this server",
                ));
            }
            let resource = spec.resource.as_deref().unwrap_or("http://localhost/");
            metadata_for(spec, resource.to_string())?;
            jwt(spec)
        }
    }
}

/// Install the layers that run inside the transport, on decoded MCP requests.
///
/// One call for all of them: `HttpTransport::layer` replaces the layer of an
/// earlier call instead of stacking on it (see ENGINE_PROPOSALS.md). The scope
/// layer is the outer one, so a request it refuses reaches nothing else.
fn with_layers(
    transport: HttpTransport,
    inner: Option<UnknownToolLayer>,
    scopes: Option<ScopeEnforcementLayer>,
) -> HttpTransport {
    match (inner, scopes) {
        (None, None) => transport,
        (Some(inner), None) => transport.layer(inner),
        (None, Some(scopes)) => transport.layer(scopes),
        (Some(inner), Some(scopes)) => transport.layer(tower_layer::Stack::new(inner, scopes)),
    }
}

/// Turn the transport into the HTTP application, with `http.auth` applied.
/// `inner` is a layer the spec asked for besides authentication.
pub(crate) async fn into_router(
    transport: HttpTransport,
    http: &HttpSpec,
    listener: &tokio::net::TcpListener,
    inner: Option<UnknownToolLayer>,
) -> Result<axum::Router, BuildError> {
    let Some(auth) = &http.auth else {
        return Ok(with_layers(transport, inner, None).into_router_at(&http.path));
    };
    // Handlers read the mode through the context. The claims themselves need
    // no registration: the engine bridges `TokenClaims`, and binds each
    // session and task to their `sub`.
    let transport = transport.bridge_extension::<AuthKind>();
    let (verifier, policy, carrier, kind) = match auth {
        AuthSpec::Oauth(spec) => {
            let metadata = metadata(spec, http, listener)?;
            let verifier = Verifier::Jwt(jwt_check(spec, Some(&metadata.resource)).await?);
            let policy = scope_policy(&spec.required_scopes, &spec.tool_scopes)?;
            let kind = AuthKind("oauth");
            // The engine's resource server, put together as
            // `HttpTransport::into_oauth_router_at` does it (that helper
            // cannot be used here: it installs the scope layer with a `layer`
            // call of its own, which would drop `inner`). `OAuthLayer` in
            // front checks the token and its audience and writes challenges
            // with `resource_metadata`; the transport serves the metadata;
            // the scope layer inside applies per-operation scopes and refuses
            // a request without claims.
            let guard = OAuthLayer::new(verifier, metadata.clone()).scope_policy(policy.clone());
            let app = with_layers(transport, inner, Some(ScopeEnforcementLayer::new(policy)))
                .oauth(metadata)
                .into_router_at(&http.path)
                .layer(guard);
            return Ok(app.layer(axum::middleware::from_fn(
                move |mut request: Request, next: Next| {
                    request.extensions_mut().insert(kind);
                    next.run(request)
                },
            )));
        }
        AuthSpec::Jwt(spec) => {
            jwt_only(spec)?;
            (
                Verifier::Jwt(jwt_check(spec, spec.audience.as_deref()).await?),
                scope_policy(&spec.required_scopes, &spec.tool_scopes)?,
                Carrier::Bearer,
                AuthKind("jwt"),
            )
        }
        AuthSpec::Bearer(spec) => (
            Verifier::Static(StaticCredentials::new(&spec.tokens, "bearer token")?),
            scope_policy(&spec.required_scopes, &spec.tool_scopes)?,
            Carrier::Bearer,
            AuthKind("bearer"),
        ),
        AuthSpec::ApiKey(spec) => (
            Verifier::Static(StaticCredentials::new(&spec.keys, "api key")?),
            scope_policy(&spec.required_scopes, &spec.tool_scopes)?,
            Carrier::ApiKey(
                HeaderName::try_from(spec.header.as_str())
                    .map_err(|e| bad(format!("auth: header {}: {e}", spec.header)))?,
            ),
            AuthKind("apiKey"),
        ),
    };
    let guard = Guard {
        verifier,
        policy: policy.clone(),
        carrier,
        kind,
    };
    // Inside the transport the engine's scope layer applies the per-tool
    // scopes and refuses any request that arrives without claims.
    let app = with_layers(transport, inner, Some(ScopeEnforcementLayer::new(policy)))
        .into_router_at(&http.path);
    Ok(app.layer(axum::middleware::from_fn(
        move |request: Request, next: Next| {
            let guard = guard.clone();
            async move { guard.check(request, next).await }
        },
    )))
}
