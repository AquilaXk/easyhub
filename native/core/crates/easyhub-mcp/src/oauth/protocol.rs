//! The OAuth 2.1 wire protocol an MCP sign-in speaks: protected-resource discovery (RFC 9728),
//! authorization-server metadata (RFC 8414 / OIDC), dynamic client registration (RFC 7591),
//! PKCE (S256), the authorization-code and refresh grants, and revocation (RFC 7009). Requests
//! never follow redirects, so a token or secret only goes where it was sent.

use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::Deserialize;
use serde::Serialize;
use serde_json::Value;
use serde_json::json;
use sha2::Digest;
use sha2::Sha256;
use url::Url;

const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
/// The protocol version a discovery request names (the MCP spec revision this client speaks).
const MCP_PROTOCOL_VERSION: &str = "2025-06-18";
// WHY: bounds OAuth metadata, registration, and token responses against memory exhaustion DoS.
const MAX_OAUTH_RESPONSE_BYTES: usize = 256 * 1024;
// WHY: caps OAuth token lifetime to 365 days so unbounded expires_in values cannot create permanent grants.
const MAX_EXPIRES_IN_SECS: u64 = 365 * 86_400;
// WHY: bounds Client ID Metadata Document (CIMD) HTTPS URLs against oversized header/query abuse.
pub const MAX_CIMD_URL_BYTES: usize = 2048;

/// The `WWW-Authenticate` parameters a sign-in challenge carries.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Challenge {
    pub resource_metadata_url: Option<String>,
    pub scope: Option<String>,
    pub error: Option<String>,
}

fn extract_quoted_param(header: &str, prefix: &str) -> Option<String> {
    let after = header.find(prefix).map(|at| &header[at + prefix.len()..])?;
    let end = after.find('"')?;
    Some(after[..end].to_owned())
}

pub fn parse_challenge(header: Option<&str>) -> Challenge {
    let Some(header) = header else { return Challenge::default() };
    Challenge {
        resource_metadata_url: extract_quoted_param(header, "resource_metadata=\""),
        scope: extract_quoted_param(header, "scope=\""),
        error: extract_quoted_param(header, "error=\""),
    }
}

/// What discovery found, stored with the sign-in so a refresh needs no new discovery.
#[derive(Clone, PartialEq, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Discovery {
    #[serde(default)]
    pub authorization_server_url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resource_metadata_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resource_metadata: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub authorization_server_metadata: Option<Value>,
}

fn is_loopback_host(url: &Url) -> bool {
    match url.host() {
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        Some(url::Host::Domain(name)) => {
            let norm = easyhub_js::ssrf_guard::normalize_domain_host(name);
            norm == "localhost" || norm.ends_with(".localhost")
        }
        None => false,
    }
}

fn is_loopback_http(url: &Url) -> bool {
    url.scheme() == "http" && is_loopback_host(url)
}

/// Validates an OAuth endpoint URL: requires `https` (or loopback `http` only when the
/// configured server/issuer itself is loopback `http`), forbids embedded userinfo or fragments,
/// and rejects private/metadata literal IP or reserved hostnames for non-loopback `https` URLs.
fn is_trusted_oauth_url(url: &Url, allow_loopback_http: bool) -> bool {
    if !url.username().is_empty() || url.password().is_some() || url.fragment().is_some() {
        return false;
    }
    match url.scheme() {
        "https" => match url.host() {
            Some(url::Host::Ipv4(ip)) => easyhub_js::ssrf_guard::is_public(std::net::IpAddr::V4(ip)),
            Some(url::Host::Ipv6(ip)) => easyhub_js::ssrf_guard::is_public(std::net::IpAddr::V6(ip)),
            Some(url::Host::Domain(name)) => !easyhub_js::ssrf_guard::is_blocked_special_hostname(name),
            None => false,
        },
        "http" => allow_loopback_http && is_loopback_host(url),
        _ => false,
    }
}

/// Validates an OAuth endpoint URL advertised by `issuer`: requires `is_trusted_oauth_url`
/// (HTTPS with public non-metadata host and no userinfo/fragment for normal issuers) and keeps
/// same-origin enforcement when `issuer` itself is loopback HTTP (`allow_loopback_http`).
fn is_trusted_oauth_endpoint(url: &Url, issuer: &Url, allow_loopback_http: bool) -> bool {
    if !is_trusted_oauth_url(url, allow_loopback_http) {
        return false;
    }
    if allow_loopback_http {
        return url.origin() == issuer.origin();
    }
    true
}

/// RFC 8414 §3.3 issuer identity comparison: exact origin and normalized path (tolerating a
/// trailing slash difference), with no query or fragment.
fn issuers_match(advertised: &str, expected: &Url) -> bool {
    let Ok(adv) = Url::parse(advertised) else { return false };
    if adv.query().is_some() || adv.fragment().is_some() || !adv.username().is_empty() || adv.password().is_some() {
        return false;
    }
    adv.origin() == expected.origin() && adv.path().trim_end_matches('/') == expected.path().trim_end_matches('/')
}

/// Validates an OAuth Client ID Metadata Document (CIMD) URL per
/// draft-ietf-oauth-client-id-metadata-document §4.1 and EasyHub's SSRF guard:
/// - Must be `https://` with a public host (no private/loopback/link-local/metadata IPs or special hostnames).
/// - Must not carry userinfo, fragment, backslashes, or dot-segments (`.` / `..`, including `%2e` variants).
/// - Must have a non-root path component and fit within [`MAX_CIMD_URL_BYTES`].
pub fn validate_cimd_client_id_url(raw: &str) -> Result<Url, &'static str> {
    let trimmed = easyhub_js::js_trim(raw);
    if trimmed.is_empty() || trimmed.len() > MAX_CIMD_URL_BYTES {
        return Err("CIMD client_id URL is empty or exceeds maximum length");
    }
    if trimmed.bytes().any(|b| b.is_ascii_control() || b == b' ' || b == b'\\') {
        return Err("CIMD client_id URL contains invalid control, whitespace, or backslash characters");
    }
    let Some((raw_scheme, after_scheme)) = trimmed.split_once("://") else {
        return Err("CIMD client_id URL must use https://");
    };
    if !raw_scheme.eq_ignore_ascii_case("https") {
        return Err("CIMD client_id URL must use https");
    }
    let url = Url::parse(trimmed).map_err(|_| "CIMD client_id is not a valid URL")?;
    if url.scheme() != "https" {
        return Err("CIMD client_id URL must use https");
    }
    if !is_trusted_oauth_url(&url, false) {
        return Err("CIMD client_id URL failed SSRF/host/userinfo/fragment policy");
    }
    // Check raw path before URL normalization so `/./`, `/../`, `/.%2e/`, and `/%2e./` dot-segments cannot slip past `Url::parse`.
    let raw_path_and_more = after_scheme.find('/').map_or("", |i| &after_scheme[i..]);
    let raw_path = raw_path_and_more.split(['?', '#']).next().unwrap_or_default();
    if raw_path.is_empty() || raw_path == "/" {
        return Err("CIMD client_id URL must include a non-root path component");
    }
    let is_dot_segment = |seg: &str| {
        let decoded = seg.replace("%2e", ".").replace("%2E", ".");
        matches!(decoded.as_str(), "." | "..")
    };
    if raw_path.split('/').any(is_dot_segment) {
        return Err("CIMD client_id URL must not contain dot-segments");
    }
    if url.path().is_empty() || url.path() == "/" {
        return Err("CIMD client_id URL must include a non-root path component");
    }
    Ok(url)
}

/// Builds client registration info using a Client ID Metadata Document (CIMD) HTTPS URL when the
/// authorization server advertises `client_id_metadata_document_supported: true` and `cimd_url`
/// passes [`validate_cimd_client_id_url`].
pub fn cimd_client_info(discovery: &Discovery, cimd_url: Option<&str>) -> Option<Value> {
    if !discovery.supports_client_id_metadata_document() {
        return None;
    }
    let url = validate_cimd_client_id_url(cimd_url?).ok()?;
    Some(json!({
        "client_id": url.as_str(),
        "client_id_metadata_document": true,
    }))
}

/// Safe HTTP `Authorization: Bearer` header value (visible ASCII `VCHAR` `0x21..=0x7e` only:
/// forbids empty values, whitespace, CRLF, and control characters) for received and stored tokens.
pub fn is_safe_header_token(token: &str) -> bool {
    !token.is_empty() && token.bytes().all(|b| (0x21..=0x7e).contains(&b))
}

/// Validates `access_token` syntax and normalizes `expires_in` to `0..=MAX_EXPIRES_IN_SECS`.
fn validate_and_normalize_token_response(mut body: Value) -> Option<Value> {
    let obj = body.as_object_mut()?;
    let access_token = obj.get("access_token").and_then(Value::as_str)?;
    if !is_safe_header_token(access_token) {
        return None;
    }
    if let Some(raw_expires) = obj.get("expires_in")
        && !raw_expires.is_null()
    {
        let clamped = if let Some(u) = raw_expires.as_u64() {
            u.min(MAX_EXPIRES_IN_SECS)
        } else if let Some(i) = raw_expires.as_i64() {
            if i <= 0 { 0 } else { (i as u64).min(MAX_EXPIRES_IN_SECS) }
        } else {
            let f = raw_expires.as_f64()?;
            if !f.is_finite() {
                return None;
            }
            if f <= 0.0 { 0 } else { (f.floor() as u64).min(MAX_EXPIRES_IN_SECS) }
        };
        obj.insert("expires_in".to_owned(), Value::from(clamped));
    }
    Some(body)
}

async fn read_bounded_json(mut response: reqwest::Response) -> Option<Value> {
    if response.content_length().is_some_and(|len| len > MAX_OAUTH_RESPONSE_BYTES as u64) {
        return None;
    }
    let mut buf = Vec::new();
    while let Some(chunk) = response.chunk().await.ok()? {
        if buf.len().saturating_add(chunk.len()) > MAX_OAUTH_RESPONSE_BYTES {
            return None;
        }
        buf.extend_from_slice(&chunk);
    }
    serde_json::from_slice::<Value>(&buf).ok()
}

impl Discovery {
    fn endpoint(&self, key: &str, fallback_path: &str) -> Option<Url> {
        let issuer = Url::parse(&self.authorization_server_url).ok()?;
        let allow_loopback = is_loopback_http(&issuer);
        let advertised = self.authorization_server_metadata.as_ref().and_then(|m| m.get(key)).and_then(Value::as_str);
        let url = match advertised {
            Some(url) => Url::parse(url).ok()?,
            // A server with no metadata uses the legacy default paths.
            None if self.authorization_server_metadata.is_none() => issuer.join(fallback_path).ok()?,
            None => return None,
        };
        is_trusted_oauth_endpoint(&url, &issuer, allow_loopback).then_some(url)
    }

    pub fn authorization_endpoint(&self) -> Option<Url> {
        self.endpoint("authorization_endpoint", "/authorize")
    }

    pub fn token_endpoint(&self) -> Option<Url> {
        self.endpoint("token_endpoint", "/token")
    }

    pub fn registration_endpoint(&self) -> Option<Url> {
        self.endpoint("registration_endpoint", "/register")
    }

    pub fn revocation_endpoint(&self) -> Option<String> {
        let issuer = Url::parse(&self.authorization_server_url).ok()?;
        let allow_loopback = is_loopback_http(&issuer);
        let raw = self.authorization_server_metadata.as_ref()?.get("revocation_endpoint")?.as_str()?;
        let url = Url::parse(raw).ok()?;
        is_trusted_oauth_endpoint(&url, &issuer, allow_loopback).then(|| url.to_string())
    }

    pub fn authorization_endpoint_text(&self) -> Option<String> {
        self.authorization_endpoint().map(|u| u.to_string())
    }

    /// The scopes the authorization server offers.
    pub fn offers_scope(&self, scope: &str) -> bool {
        self.authorization_server_metadata
            .as_ref()
            .and_then(|m| m.get("scopes_supported"))
            .and_then(Value::as_array)
            .is_some_and(|list| list.iter().any(|s| s.as_str() == Some(scope)))
    }

    /// PKCE S256 must be offered when the server lists its methods.
    pub fn supports_s256(&self) -> bool {
        match self.authorization_server_metadata.as_ref().and_then(|m| m.get("code_challenge_methods_supported")) {
            Some(Value::Array(list)) => list.iter().any(|m| m.as_str() == Some("S256")),
            Some(_) => false,
            // Nothing listed: PKCE is assumed (MCP requires it).
            None => true,
        }
    }

    /// RFC 8707 resource indicator: present only when protected-resource metadata was found,
    /// using the metadata's `resource` or else the server URL without a fragment.
    pub fn resource(&self, server: &Url) -> Option<String> {
        let metadata = self.resource_metadata.as_ref()?;
        Some(metadata.get("resource").and_then(Value::as_str).map_or_else(|| strip_fragment(server).to_string(), str::to_owned))
    }

    pub fn resource_scopes(&self) -> Option<String> {
        let list = self.resource_metadata.as_ref()?.get("scopes_supported")?.as_array()?;
        let joined: Vec<&str> = list.iter().filter_map(Value::as_str).collect();
        (!joined.is_empty()).then(|| joined.join(" "))
    }

    /// RFC 9207 §3: whether the authorization server declares it returns the `iss` parameter in
    /// authorization responses for mix-up attack defense.
    pub fn supports_iss_parameter(&self) -> bool {
        self.authorization_server_metadata.as_ref().and_then(|m| m.get("authorization_response_iss_parameter_supported")).and_then(Value::as_bool) == Some(true)
    }

    /// Authoritative issuer identifier advertised in AS metadata (falling back to the discovered
    /// authorization server URL when metadata carries no explicit `issuer`).
    pub fn expected_issuer(&self) -> Option<String> {
        self.authorization_server_metadata
            .as_ref()
            .and_then(|m| m.get("issuer"))
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .or_else(|| (!self.authorization_server_url.is_empty()).then(|| self.authorization_server_url.clone()))
    }

    /// Expected `iss` callback parameter when RFC 9207 enforcement is active for this server.
    pub fn expected_callback_issuer(&self) -> Option<String> {
        self.supports_iss_parameter().then(|| self.expected_issuer()).flatten()
    }

    /// Builds the fail-closed [`crate::oauth::callback::IssuerExpectation`] for this discovery:
    /// whenever the AS advertises `authorization_response_iss_parameter_supported: true`, this
    /// always returns `Required(...)` (even with an empty string if issuer metadata is missing,
    /// which fails closed instead of silently disabling RFC 9207 verification).
    pub fn callback_issuer_expectation(&self) -> crate::oauth::callback::IssuerExpectation {
        if self.supports_iss_parameter() {
            crate::oauth::callback::IssuerExpectation::Required(self.expected_issuer().unwrap_or_default())
        } else {
            crate::oauth::callback::IssuerExpectation::NotRequired
        }
    }

    /// Whether the authorization server advertises Client ID Metadata Document (CIMD) support.
    pub fn supports_client_id_metadata_document(&self) -> bool {
        self.authorization_server_metadata.as_ref().and_then(|m| m.get("client_id_metadata_document_supported")).and_then(Value::as_bool) == Some(true)
    }
}

fn strip_fragment(url: &Url) -> Url {
    let mut url = url.clone();
    url.set_fragment(None);
    url
}

fn origin_root(url: &Url) -> String {
    url.join("/").map_or_else(|_| url.to_string(), Into::into)
}

enum MetadataFetch {
    Found(Value),
    Miss,
    ServerError,
}

/// A token endpoint failure.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum TokenError {
    /// The server answered with an OAuth error code (`invalid_grant`, `invalid_client`, …).
    Oauth(String),
    /// Anything else: network, malformed answer, no endpoint.
    Failed,
}

/// The client a request is made as.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ClientCredentials {
    pub client_id: String,
    pub client_secret: Option<String>,
}

impl ClientCredentials {
    pub fn from_info(info: &Value) -> Option<Self> {
        Some(Self {
            client_id: info.get("client_id")?.as_str()?.to_owned(),
            client_secret: info.get("client_secret").and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_owned),
        })
    }
}

pub struct Protocol {
    client: reqwest::Client,
}

pub struct Pkce {
    pub verifier: String,
    pub challenge: String,
}

pub fn pkce() -> Pkce {
    let verifier = URL_SAFE_NO_PAD.encode(rand::random::<[u8; 48]>());
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    Pkce { verifier, challenge }
}

pub fn random_state() -> String {
    URL_SAFE_NO_PAD.encode(rand::random::<[u8; 32]>())
}

impl Protocol {
    pub fn new() -> Result<Self, String> {
        let client =
            reqwest::Client::builder().redirect(reqwest::redirect::Policy::none()).timeout(REQUEST_TIMEOUT).build().map_err(|e| e.without_url().to_string())?;
        Ok(Self { client })
    }

    async fn get_json(&self, url: &Url) -> MetadataFetch {
        // A built-in Google connector's address is answered in this process, never on the network.
        if let Some(metadata) = crate::google_mcp::protected_resource(url) {
            return MetadataFetch::Found(metadata);
        }
        let Ok(response) =
            self.client.get(url.clone()).header(reqwest::header::ACCEPT, "application/json").header("MCP-Protocol-Version", MCP_PROTOCOL_VERSION).send().await
        else {
            return MetadataFetch::Miss;
        };
        if response.status().is_server_error() {
            return MetadataFetch::ServerError;
        }
        if !response.status().is_success() {
            return MetadataFetch::Miss;
        }
        match read_bounded_json(response).await.filter(Value::is_object) {
            Some(metadata) => MetadataFetch::Found(metadata),
            None => MetadataFetch::Miss,
        }
    }

    /// The protected-resource metadata of `server`: the challenge's hint (strictly same-origin and
    /// trusted scheme), else the path-aware well-known URL, else the root one.
    async fn resource_metadata(&self, server: &Url, hint: Option<&str>) -> Option<(Value, String)> {
        let allow_loopback = is_loopback_http(server);
        let mut candidates: Vec<String> = Vec::new();
        if let Some(hint) = hint {
            let Ok(hint_url) = Url::parse(hint) else { return None };
            if !is_trusted_oauth_url(&hint_url, allow_loopback) || hint_url.origin() != server.origin() {
                return None;
            }
            candidates.push(hint.to_owned());
        } else {
            let path = server.path().trim_end_matches('/');
            let origin = server.origin().ascii_serialization();
            if !path.is_empty() {
                candidates.push(format!("{origin}/.well-known/oauth-protected-resource{path}"));
            }
            candidates.push(format!("{origin}/.well-known/oauth-protected-resource"));
        }
        for candidate in candidates {
            let Ok(url) = Url::parse(&candidate) else { continue };
            if !is_trusted_oauth_url(&url, allow_loopback) {
                continue;
            }
            match self.get_json(&url).await {
                MetadataFetch::Found(metadata) => {
                    // RFC 9728: if the protected-resource document names a `resource`, it must belong to this server's origin.
                    if let Some(advertised_resource) = metadata.get("resource") {
                        let Some(res_url) = advertised_resource.as_str().and_then(|s| Url::parse(s).ok()) else {
                            continue;
                        };
                        if res_url.origin() != server.origin() {
                            continue;
                        }
                    }
                    return Some((metadata, candidate));
                }
                MetadataFetch::Miss => continue,
                MetadataFetch::ServerError => return None,
            }
        }
        None
    }

    async fn server_metadata(&self, issuer: &Url) -> Result<Option<Value>, TokenError> {
        let allow_loopback = is_loopback_http(issuer);
        if !is_trusted_oauth_url(issuer, allow_loopback) {
            return Err(TokenError::Failed);
        }
        let path = issuer.path().trim_end_matches('/');
        let origin = issuer.origin().ascii_serialization();
        let candidates = if path.is_empty() {
            vec![format!("{origin}/.well-known/oauth-authorization-server"), format!("{origin}/.well-known/openid-configuration")]
        } else {
            vec![
                format!("{origin}/.well-known/oauth-authorization-server{path}"),
                format!("{origin}/.well-known/openid-configuration{path}"),
                format!("{origin}{path}/.well-known/openid-configuration"),
            ]
        };
        for candidate in candidates {
            let Ok(url) = Url::parse(&candidate) else { continue };
            match self.get_json(&url).await {
                MetadataFetch::Found(metadata) => {
                    // RFC 8414 §2 & §3.3: `issuer` is REQUIRED and MUST match the discovered issuer identifier.
                    let Some(adv_str) = metadata.get("issuer").and_then(Value::as_str) else { continue };
                    if !issuers_match(adv_str, issuer) {
                        continue;
                    }
                    let endpoint_ok = |key: &str, required: bool| match metadata.get(key) {
                        Some(Value::String(raw)) => Url::parse(raw).is_ok_and(|u| is_trusted_oauth_endpoint(&u, issuer, allow_loopback)),
                        Some(_) => false,
                        None => !required,
                    };
                    if endpoint_ok("authorization_endpoint", true)
                        && endpoint_ok("token_endpoint", true)
                        && endpoint_ok("registration_endpoint", false)
                        && endpoint_ok("revocation_endpoint", false)
                    {
                        return Ok(Some(metadata));
                    }
                }
                MetadataFetch::Miss => continue,
                MetadataFetch::ServerError => return Err(TokenError::Failed),
            }
        }
        Ok(None)
    }

    pub async fn discover(&self, server: &Url, hint: Option<&str>) -> Result<Discovery, TokenError> {
        let allow_loopback = is_loopback_http(server);
        let resource = self.resource_metadata(server, hint).await;
        let authorization_server_url =
            match resource.as_ref().and_then(|(m, _)| m.get("authorization_servers")?.as_array()?.first()?.as_str()).filter(|s| !s.is_empty()) {
                Some(advertised) => {
                    let parsed = Url::parse(advertised).map_err(|_| TokenError::Failed)?;
                    if !is_trusted_oauth_url(&parsed, allow_loopback) {
                        return Err(TokenError::Failed);
                    }
                    advertised.to_owned()
                }
                None => origin_root(server),
            };
        let authorization_server_metadata = match Url::parse(&authorization_server_url) {
            Ok(issuer) => self.server_metadata(&issuer).await?,
            Err(_) => None,
        };
        Ok(Discovery {
            authorization_server_url,
            resource_metadata_url: resource.as_ref().map(|(_, url)| url.clone()),
            resource_metadata: resource.map(|(m, _)| m),
            authorization_server_metadata,
        })
    }

    /// RFC 7591 dynamic client registration.
    pub async fn register(&self, discovery: &Discovery, redirect_uri: &str, scope: Option<&str>) -> Result<Value, TokenError> {
        let endpoint = discovery.registration_endpoint().ok_or(TokenError::Failed)?;
        let mut metadata = json!({
            "client_name": "EasyHub",
            "redirect_uris": [redirect_uri],
            "grant_types": ["authorization_code", "refresh_token"],
            "response_types": ["code"],
            "token_endpoint_auth_method": "none",
        });
        if let Some(scope) = scope {
            metadata["scope"] = Value::String(scope.to_owned());
        }
        let response = self.client.post(endpoint).json(&metadata).send().await.map_err(|_| TokenError::Failed)?;
        if !response.status().is_success() {
            return Err(TokenError::Failed);
        }
        let info: Value = read_bounded_json(response).await.ok_or(TokenError::Failed)?;
        ClientCredentials::from_info(&info).map(|_| info).ok_or(TokenError::Failed)
    }

    /// Resolves client registration for a server without a static client: prefers RFC 7591 dynamic
    /// client registration when available, and falls back to Client ID Metadata Document (CIMD)
    /// when DCR is disabled or refused and the server advertises `client_id_metadata_document_supported: true`.
    pub async fn resolve_client_registration(
        &self,
        discovery: &Discovery,
        redirect_uri: &str,
        scope: Option<&str>,
        cimd_url: Option<&str>,
    ) -> Result<Value, TokenError> {
        if discovery.registration_endpoint().is_some() {
            match self.register(discovery, redirect_uri, scope).await {
                Ok(info) => return Ok(info),
                Err(err) => {
                    if let Some(info) = cimd_client_info(discovery, cimd_url) {
                        return Ok(info);
                    }
                    return Err(err);
                }
            }
        }
        cimd_client_info(discovery, cimd_url).ok_or(TokenError::Failed)
    }

    /// One token request (`authorization_code` or `refresh_token`).
    pub async fn token(
        &self,
        discovery: &Discovery,
        client: &ClientCredentials,
        mut form: Vec<(&str, String)>,
        resource: Option<String>,
    ) -> Result<Value, TokenError> {
        let endpoint = discovery.token_endpoint().ok_or(TokenError::Failed)?;
        if let Some(resource) = resource {
            form.push(("resource", resource));
        }
        let methods: Vec<&str> = discovery
            .authorization_server_metadata
            .as_ref()
            .and_then(|m| m.get("token_endpoint_auth_methods_supported"))
            .and_then(Value::as_array)
            .map(|list| list.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default();
        let mut request = self.client.post(endpoint).header(reqwest::header::ACCEPT, "application/json");
        match &client.client_secret {
            Some(secret) if methods.is_empty() || methods.contains(&"client_secret_basic") => {
                request = request.basic_auth(&client.client_id, Some(secret));
            }
            Some(secret) if methods.contains(&"client_secret_post") => {
                form.push(("client_id", client.client_id.clone()));
                form.push(("client_secret", secret.clone()));
            }
            _ => form.push(("client_id", client.client_id.clone())),
        }
        let response = request.form(&form).send().await.map_err(|_| TokenError::Failed)?;
        let status = response.status();
        let body: Value = read_bounded_json(response).await.unwrap_or(Value::Null);
        if status.is_success() {
            return validate_and_normalize_token_response(body).ok_or(TokenError::Failed);
        }
        match body.get("error").and_then(Value::as_str) {
            Some(code) => Err(TokenError::Oauth(code.to_owned())),
            None => Err(TokenError::Failed),
        }
    }

    /// RFC 7009: revokes the grant at `discovery`'s validated revocation endpoint; true when the server confirmed it.
    pub async fn revoke(&self, discovery: &Discovery, token: &str, is_refresh: bool, client: &ClientCredentials) -> bool {
        let Some(endpoint) = discovery.revocation_endpoint() else { return false };
        let Ok(url) = Url::parse(&endpoint) else { return false };
        let mut form = vec![
            ("token", token.to_owned()),
            ("token_type_hint", if is_refresh { "refresh_token" } else { "access_token" }.to_owned()),
            ("client_id", client.client_id.clone()),
        ];
        if let Some(secret) = &client.client_secret {
            form.push(("client_secret", secret.clone()));
        }
        match self.client.post(url).timeout(Duration::from_secs(5)).form(&form).send().await {
            Ok(response) => response.status().is_success(),
            Err(_) => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn challenge_parameters_are_read_from_the_header() {
        let header = r#"Bearer error="insufficient_scope", scope="a b", resource_metadata="https://x/.well-known/oauth-protected-resource""#;
        let challenge = parse_challenge(Some(header));
        assert_eq!(challenge.error.as_deref(), Some("insufficient_scope"));
        assert_eq!(challenge.scope.as_deref(), Some("a b"));
        assert_eq!(challenge.resource_metadata_url.as_deref(), Some("https://x/.well-known/oauth-protected-resource"));
        assert_eq!(parse_challenge(None), Challenge::default());
    }

    #[test]
    fn endpoints_come_from_metadata_or_the_legacy_defaults() {
        let bare = Discovery { authorization_server_url: "https://as.example/mcp".into(), ..Discovery::default() };
        assert_eq!(bare.token_endpoint().unwrap().as_str(), "https://as.example/token");
        let with = Discovery {
            authorization_server_metadata: Some(json!({"token_endpoint": "https://as.example/t", "authorization_endpoint": "https://as.example/a"})),
            ..bare.clone()
        };
        assert_eq!(with.token_endpoint().unwrap().as_str(), "https://as.example/t");
        assert!(with.registration_endpoint().is_none(), "advertised metadata without registration means none");
        assert!(
            with.supports_s256()
                && !Discovery { authorization_server_metadata: Some(json!({"code_challenge_methods_supported": ["plain"]})), ..bare }.supports_s256()
        );
    }

    #[test]
    fn pkce_challenge_is_the_s256_of_the_verifier() {
        let pair = pkce();
        assert_eq!(pair.challenge, URL_SAFE_NO_PAD.encode(Sha256::digest(pair.verifier.as_bytes())));
        assert!(pair.verifier.len() >= 43);
    }

    #[test]
    fn oauth_url_issuer_and_token_boundaries_fail_closed() {
        assert!(is_trusted_oauth_url(&Url::parse("https://as.example/token").unwrap(), false));
        assert!(is_trusted_oauth_url(&Url::parse("https://oauth2.googleapis.com/token").unwrap(), false));
        assert!(is_trusted_oauth_url(&Url::parse("http://127.0.0.1:8080/token").unwrap(), true));
        for bad in [
            "http://as.example/token",
            "http://127.0.0.1:8080/token",
            "https://user:pass@as.example/token",
            "https://as.example/token#frag",
            "https://169.254.169.254/latest",
            "https://127.0.0.1/token",
            "https://localhost/token",
            "https://sub.localhost/token",
            "https://metadata.google.internal/token",
            "javascript:alert(1)",
        ] {
            assert!(!is_trusted_oauth_url(&Url::parse(bad).unwrap(), false), "expected untrusted: {bad}");
        }

        let expected = Url::parse("https://as.example/tenant/").unwrap();
        assert!(issuers_match("https://as.example/tenant", &expected));
        assert!(issuers_match("https://as.example/tenant/", &expected));
        assert!(!issuers_match("https://evil.example/tenant", &expected));
        assert!(!issuers_match("https://as.example/other", &expected));
        assert!(!issuers_match("https://as.example/tenant?x=1", &expected));

        let bad_discovery = Discovery {
            authorization_server_url: "https://as.example/".into(),
            authorization_server_metadata: Some(json!({
                "authorization_endpoint": "http://as.example/auth",
                "token_endpoint": "https://user:pw@as.example/token",
                "revocation_endpoint": "https://169.254.169.254/revoke",
            })),
            ..Discovery::default()
        };
        assert!(bad_discovery.authorization_endpoint().is_none());
        assert!(bad_discovery.token_endpoint().is_none());
        assert!(bad_discovery.revocation_endpoint().is_none());

        // Cross-origin public HTTPS endpoints (e.g., Dropbox, Vercel, Google) are accepted for
        // HTTPS issuers, while HTTP downgrades, loopback, private/metadata hosts, and userinfo
        // remain rejected.
        let dropbox = Discovery {
            authorization_server_url: "https://www.dropbox.com".into(),
            authorization_server_metadata: Some(json!({
                "authorization_endpoint": "https://www.dropbox.com/oauth2/authorize",
                "token_endpoint": "https://api.dropboxapi.com/oauth2/token",
                "revocation_endpoint": "https://api.dropboxapi.com/2/auth/token/revoke",
            })),
            ..Discovery::default()
        };
        assert_eq!(dropbox.authorization_endpoint().unwrap().as_str(), "https://www.dropbox.com/oauth2/authorize");
        assert_eq!(dropbox.token_endpoint().unwrap().as_str(), "https://api.dropboxapi.com/oauth2/token");
        assert_eq!(dropbox.revocation_endpoint().as_deref(), Some("https://api.dropboxapi.com/2/auth/token/revoke"));

        let vercel = Discovery {
            authorization_server_url: "https://vercel.com".into(),
            authorization_server_metadata: Some(json!({
                "authorization_endpoint": "https://vercel.com/oauth/authorize",
                "token_endpoint": "https://api.vercel.com/v2/oauth/access_token",
                "revocation_endpoint": "https://api.vercel.com/v2/oauth/revoke",
            })),
            ..Discovery::default()
        };
        assert_eq!(vercel.token_endpoint().unwrap().as_str(), "https://api.vercel.com/v2/oauth/access_token");
        assert_eq!(vercel.revocation_endpoint().as_deref(), Some("https://api.vercel.com/v2/oauth/revoke"));

        let google = Discovery {
            authorization_server_url: "https://accounts.google.com".into(),
            authorization_server_metadata: Some(json!({
                "authorization_endpoint": "https://accounts.google.com/o/oauth2/v2/auth",
                "token_endpoint": "https://oauth2.googleapis.com/token",
                "revocation_endpoint": "https://oauth2.googleapis.com/revoke",
            })),
            ..Discovery::default()
        };
        assert_eq!(google.token_endpoint().unwrap().as_str(), "https://oauth2.googleapis.com/token");
        assert_eq!(google.revocation_endpoint().as_deref(), Some("https://oauth2.googleapis.com/revoke"));

        let https_bad_endpoints = Discovery {
            authorization_server_url: "https://as.example/".into(),
            authorization_server_metadata: Some(json!({
                "authorization_endpoint": "http://127.0.0.1:8080/auth",
                "token_endpoint": "https://10.0.0.1/token",
                "registration_endpoint": "http://api.as.example/register",
                "revocation_endpoint": "https://localhost/revoke",
            })),
            ..Discovery::default()
        };
        assert!(https_bad_endpoints.authorization_endpoint().is_none());
        assert!(https_bad_endpoints.token_endpoint().is_none());
        assert!(https_bad_endpoints.registration_endpoint().is_none());
        assert!(https_bad_endpoints.revocation_endpoint().is_none());

        // Loopback HTTP issuers stay pinned to their exact loopback origin.
        let loopback = Discovery {
            authorization_server_url: "http://127.0.0.1:8080/".into(),
            authorization_server_metadata: Some(json!({
                "authorization_endpoint": "http://127.0.0.1:8080/auth",
                "token_endpoint": "http://127.0.0.1:9999/token",
                "revocation_endpoint": "https://evil.example/revoke",
            })),
            ..Discovery::default()
        };
        assert_eq!(loopback.authorization_endpoint().unwrap().as_str(), "http://127.0.0.1:8080/auth");
        assert!(loopback.token_endpoint().is_none());
        assert!(loopback.revocation_endpoint().is_none());

        assert!(validate_and_normalize_token_response(json!({"access_token": "abc.def_123~+/=-"})).is_some());
        assert!(validate_and_normalize_token_response(json!({"access_token": "sl.B!opaque:token_123"})).is_some());
        assert!(validate_and_normalize_token_response(json!({"access_token": "tok\r\nX-Injected: 1"})).is_none());
        assert!(validate_and_normalize_token_response(json!({"access_token": "tok with space"})).is_none());
        assert!(validate_and_normalize_token_response(json!({"access_token": "tok\x00nul"})).is_none());
        assert!(validate_and_normalize_token_response(json!({"access_token": "tok\x7fdel"})).is_none());
        assert!(validate_and_normalize_token_response(json!({"access_token": ""})).is_none());

        let capped = validate_and_normalize_token_response(json!({"access_token": "ok", "expires_in": 999_999_999u64})).unwrap();
        assert_eq!(capped["expires_in"].as_u64(), Some(MAX_EXPIRES_IN_SECS));
        let floored = validate_and_normalize_token_response(json!({"access_token": "ok", "expires_in": -50})).unwrap();
        assert_eq!(floored["expires_in"].as_u64(), Some(0));
        assert!(validate_and_normalize_token_response(json!({"access_token": "ok", "expires_in": "soon"})).is_none());
    }

    #[test]
    fn cimd_url_validation_enforces_https_ssrf_guard_path_and_no_dot_segments() {
        assert_eq!(
            validate_cimd_client_id_url("https://client.example.com/oauth/client-metadata.json").unwrap().as_str(),
            "https://client.example.com/oauth/client-metadata.json"
        );
        for bad in [
            "",
            "http://client.example.com/client.json",
            "https://client.example.com",
            "https://client.example.com/",
            "https://user:pass@client.example.com/client.json",
            "https://client.example.com/client.json#frag",
            "https://client.example.com/a/../client.json",
            "https://client.example.com/./client.json",
            "https://client.example.com/%2e%2e/client.json",
            "https://client.example.com/a/.%2e/client.json",
            "https://client.example.com/a/%2E./client.json",
            "https://client.example.com/a/..\\client.json",
            "https:/client.example.com/client.json",
            "https://127.0.0.1/client.json",
            "https://169.254.169.254/latest/meta-data",
            "https://localhost/client.json",
            "https://metadata.google.internal/client.json",
            "https://10.0.0.5/client.json",
            "https://[::1]/client.json",
        ] {
            assert!(validate_cimd_client_id_url(bad).is_err(), "expected CIMD rejection for {bad:?}");
        }
        let oversized = format!("https://client.example.com/{}", "a".repeat(MAX_CIMD_URL_BYTES));
        assert!(validate_cimd_client_id_url(&oversized).is_err());
    }

    #[tokio::test]
    async fn resolve_client_registration_falls_back_to_cimd_when_dcr_is_disabled() {
        let protocol = Protocol::new().unwrap();
        let dcr_disabled_with_cimd = Discovery {
            authorization_server_url: "https://as.example".into(),
            authorization_server_metadata: Some(json!({
                "issuer": "https://as.example",
                "authorization_endpoint": "https://as.example/authorize",
                "token_endpoint": "https://as.example/token",
                "authorization_response_iss_parameter_supported": true,
                "client_id_metadata_document_supported": true,
            })),
            ..Discovery::default()
        };
        assert_eq!(dcr_disabled_with_cimd.expected_callback_issuer().as_deref(), Some("https://as.example"));
        assert_eq!(dcr_disabled_with_cimd.callback_issuer_expectation(), crate::oauth::callback::IssuerExpectation::Required("https://as.example".into()));
        // Fail-closed: if AS claims RFC 9207 support but issuer is missing/empty, expectation MUST stay Required (never NotRequired).
        let iss_supported_missing_issuer = Discovery {
            authorization_server_url: String::new(),
            authorization_server_metadata: Some(json!({ "authorization_response_iss_parameter_supported": true })),
            ..Discovery::default()
        };
        assert_eq!(iss_supported_missing_issuer.callback_issuer_expectation(), crate::oauth::callback::IssuerExpectation::Required(String::new()));
        assert!(!crate::oauth::callback::verify_callback_issuer(&[], &iss_supported_missing_issuer.callback_issuer_expectation()));
        assert!(!crate::oauth::callback::verify_callback_issuer(&[String::new()], &iss_supported_missing_issuer.callback_issuer_expectation()));
        assert!(dcr_disabled_with_cimd.supports_client_id_metadata_document());

        // Valid CIMD URL succeeds without DCR.
        let info = protocol
            .resolve_client_registration(
                &dcr_disabled_with_cimd,
                "http://127.0.0.1:4444/oauth/callback",
                None,
                Some("https://app.example.com/oauth/client.json"),
            )
            .await
            .expect("CIMD fallback succeeds");
        assert_eq!(info["client_id"], "https://app.example.com/oauth/client.json");
        assert_eq!(info["client_id_metadata_document"], true);

        // Missing or SSRF CIMD URL fails closed when DCR is disabled.
        assert_eq!(
            protocol.resolve_client_registration(&dcr_disabled_with_cimd, "http://127.0.0.1:4444/oauth/callback", None, None).await,
            Err(TokenError::Failed)
        );
        assert_eq!(
            protocol
                .resolve_client_registration(&dcr_disabled_with_cimd, "http://127.0.0.1:4444/oauth/callback", None, Some("https://169.254.169.254/c.json"))
                .await,
            Err(TokenError::Failed)
        );

        // Server that does NOT advertise CIMD fails closed even if client passes a CIMD URL.
        let no_cimd = Discovery {
            authorization_server_url: "https://as.example".into(),
            authorization_server_metadata: Some(json!({
                "issuer": "https://as.example",
                "authorization_endpoint": "https://as.example/authorize",
                "token_endpoint": "https://as.example/token",
                "client_id_metadata_document_supported": false,
            })),
            ..Discovery::default()
        };
        assert_eq!(
            protocol
                .resolve_client_registration(&no_cimd, "http://127.0.0.1:4444/oauth/callback", None, Some("https://app.example.com/oauth/client.json"))
                .await,
            Err(TokenError::Failed)
        );
    }
}
