//! Embedded static Web UI HTTP/1.1 server for the EasyHub daemon.
//!
//! Enforces:
//! - Fail-closed authentication when bound outside loopback (`Authorization: Bearer <token>`).
//! - Strict path validation (blocks `..`, `.`, backslashes, NUL/control bytes, invalid percent
//!   encoding, dotfiles, and symlinks at every path component including `.br`/`.gz` sidecars).
//! - Strict `404 Not Found` for `/.well-known` and `/.well-known/*` (never falls back to SPA).
//! - Pre-compressed `.br` / `.gz` content negotiation honoring `Accept-Encoding` q-values.
//! - Hardened security headers and bounded static file reads (`MAX_STATIC_FILE_BYTES`).

use std::io::BufRead;
use std::io::BufReader;
use std::io::Read;
use std::io::Write;
use std::net::SocketAddr;
use std::net::TcpListener;
use std::net::TcpStream;
use std::path::Component;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering;
use std::thread::JoinHandle;
use std::time::Duration;

use easyhub_fsio::File;
use easyhub_fsio::ReadProof;
use easyhub_fsio::Unlaned;

use crate::lifecycle::ct_eq;

// WHY: fail-closed cap on a single static asset read into memory so oversized files cannot OOM the daemon.
pub const MAX_STATIC_FILE_BYTES: u64 = 16 * 1024 * 1024;
// WHY: fail-closed cap on raw HTTP request target length before percent-decoding.
pub const MAX_REQUEST_PATH_BYTES: usize = 2_048;
// WHY: bounds HTTP/1.1 request head bytes read per connection to resist slow-loris / header floods.
pub const MAX_HTTP_HEAD_BYTES: usize = 16 * 1024;
// WHY: bounds Accept-Encoding header length before q-value parsing.
pub const MAX_ACCEPT_ENCODING_BYTES: usize = 512;
// WHY: bounds Authorization header length before constant-time token comparison.
pub const MAX_AUTH_HEADER_BYTES: usize = 512;
// WHY: minimum entropy length for non-loopback bearer tokens.
pub const MIN_AUTH_TOKEN_BYTES: usize = 32;
// WHY: caps concurrent static HTTP worker threads so a peer flood cannot exhaust OS threads.
pub const MAX_CONCURRENT_CONNECTIONS: usize = 32;
// WHY: bounds per-connection read/write wait so silent clients release worker threads promptly.
pub const HTTP_IO_TIMEOUT: Duration = Duration::from_secs(5);

const CSP_HEADER: &str = "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; font-src 'self' data:; connect-src 'self' ws: wss:; frame-ancestors 'none'; base-uri 'self'; object-src 'none'";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContentEncoding {
    Identity,
    Gzip,
    Brotli,
}

impl ContentEncoding {
    pub const fn header_value(self) -> Option<&'static str> {
        match self {
            Self::Identity => None,
            Self::Gzip => Some("gzip"),
            Self::Brotli => Some("br"),
        }
    }

    const fn file_suffix(self) -> Option<&'static str> {
        match self {
            Self::Identity => None,
            Self::Gzip => Some(".gz"),
            Self::Brotli => Some(".br"),
        }
    }
}

#[derive(Clone, Debug)]
pub struct StaticWebUiConfig {
    pub root_dir: PathBuf,
    pub bind_addr: SocketAddr,
    pub auth_token: Option<String>,
    pub spa_fallback: bool,
    pub max_file_bytes: u64,
}

impl StaticWebUiConfig {
    pub fn loopback(root_dir: PathBuf, port: u16) -> Self {
        Self { root_dir, bind_addr: SocketAddr::from(([127, 0, 0, 1], port)), auth_token: None, spa_fallback: true, max_file_bytes: MAX_STATIC_FILE_BYTES }
    }

    pub fn validate(&self) -> Result<(), StaticWebUiError> {
        if self.max_file_bytes == 0 || self.max_file_bytes > MAX_STATIC_FILE_BYTES {
            return Err(StaticWebUiError::InvalidMaxFileBytes(self.max_file_bytes));
        }
        match &self.auth_token {
            None => {
                if !self.bind_addr.ip().is_loopback() {
                    return Err(StaticWebUiError::AuthTokenRequiredForNonLoopback(self.bind_addr));
                }
            }
            Some(token) => {
                if !is_valid_auth_token(token) {
                    return Err(StaticWebUiError::WeakAuthToken);
                }
            }
        }
        Ok(())
    }
}

#[derive(Debug, thiserror::Error)]
pub enum StaticWebUiError {
    #[error("refusing non-loopback static Web UI bind on {0} without a valid auth token")]
    AuthTokenRequiredForNonLoopback(SocketAddr),
    #[error("static Web UI auth token must be at least {MIN_AUTH_TOKEN_BYTES} printable non-whitespace ASCII bytes")]
    WeakAuthToken,
    #[error("max_file_bytes ({0}) must be in 1..={MAX_STATIC_FILE_BYTES}")]
    InvalidMaxFileBytes(u64),
    #[error("invalid static Web UI root directory: {0}")]
    InvalidRootDir(String),
    #[error("binding static Web UI listener: {0}")]
    Bind(#[source] std::io::Error),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HttpMethod {
    Get,
    Head,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StaticHttpRequest {
    pub method: String,
    pub target: String,
    pub accept_encoding: Option<String>,
    pub authorization: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StaticHttpResponse {
    pub status: u16,
    pub reason: &'static str,
    pub content_type: &'static str,
    pub content_encoding: Option<ContentEncoding>,
    pub cache_control: &'static str,
    pub allow: Option<&'static str>,
    pub www_authenticate: Option<&'static str>,
    pub content_length: usize,
    pub body: Vec<u8>,
}

impl StaticHttpResponse {
    fn plain(status: u16, reason: &'static str, message: &'static str) -> Self {
        let body = message.as_bytes().to_vec();
        let content_length = body.len();
        Self {
            status,
            reason,
            content_type: "text/plain; charset=utf-8",
            content_encoding: None,
            cache_control: "no-store",
            allow: None,
            www_authenticate: None,
            content_length,
            body,
        }
    }

    pub fn write_to(&self, out: &mut impl Write) -> std::io::Result<()> {
        write!(
            out,
            "HTTP/1.1 {} {}\r\n\
             Content-Type: {}\r\n\
             Content-Length: {}\r\n\
             Cache-Control: {}\r\n\
             Vary: Accept-Encoding\r\n\
             X-Content-Type-Options: nosniff\r\n\
             X-Frame-Options: DENY\r\n\
             Referrer-Policy: no-referrer\r\n\
             Cross-Origin-Opener-Policy: same-origin\r\n\
             Content-Security-Policy: {}\r\n\
             Connection: close\r\n",
            self.status, self.reason, self.content_type, self.content_length, self.cache_control, CSP_HEADER,
        )?;
        if let Some(encoding) = self.content_encoding.and_then(ContentEncoding::header_value) {
            write!(out, "Content-Encoding: {encoding}\r\n")?;
        }
        if let Some(allow) = self.allow {
            write!(out, "Allow: {allow}\r\n")?;
        }
        if let Some(www_auth) = self.www_authenticate {
            write!(out, "WWW-Authenticate: {www_auth}\r\n")?;
        }
        out.write_all(b"\r\n")?;
        if !self.body.is_empty() {
            out.write_all(&self.body)?;
        }
        out.flush()
    }
}

fn is_valid_auth_token(token: &str) -> bool {
    token.len() >= MIN_AUTH_TOKEN_BYTES && token.len() <= MAX_AUTH_HEADER_BYTES && token.bytes().all(|b| b.is_ascii_graphic())
}

fn verify_bearer(authorization: Option<&str>, expected: &str) -> bool {
    let Some(header) = authorization else {
        return false;
    };
    if header.len() > MAX_AUTH_HEADER_BYTES {
        return false;
    }
    let Some((scheme, presented)) = header.split_once(' ') else {
        return false;
    };
    scheme.eq_ignore_ascii_case("Bearer") && ct_eq(presented, expected)
}

#[derive(Debug, PartialEq, Eq)]
enum PathVerdict {
    Segments(Vec<String>),
    WellKnownStrict404,
    BadRequest,
    Forbidden,
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn percent_decode_strict(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut idx = 0usize;
    while idx < bytes.len() {
        let b = bytes[idx];
        if b < 0x20 || b == 0x7f || b == b'\\' {
            return None;
        }
        if b == b'%' {
            if idx + 2 >= bytes.len() {
                return None;
            }
            let hi = hex_value(bytes[idx + 1])?;
            let lo = hex_value(bytes[idx + 2])?;
            let decoded = (hi << 4) | lo;
            if decoded < 0x20 || decoded == 0x7f || decoded == b'\\' {
                return None;
            }
            out.push(decoded);
            idx += 3;
        } else {
            out.push(b);
            idx += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn classify_request_path(raw_target: &str) -> PathVerdict {
    let raw_path = raw_target.split('?').next().unwrap_or(raw_target);
    if raw_path.is_empty() || raw_path.len() > MAX_REQUEST_PATH_BYTES || !raw_path.starts_with('/') || raw_path.contains('#') {
        return PathVerdict::BadRequest;
    }
    let Some(decoded) = percent_decode_strict(raw_path) else {
        return PathVerdict::BadRequest;
    };
    if !decoded.starts_with('/') {
        return PathVerdict::BadRequest;
    }

    let mut segments = Vec::new();
    for segment in decoded.split('/') {
        if segment.is_empty() {
            continue;
        }
        if segment == "." || segment == ".." {
            return PathVerdict::Forbidden;
        }
        if segment.bytes().any(|b| b < 0x20 || b == 0x7f || b == b'\\' || b == b'/') {
            return PathVerdict::BadRequest;
        }
        segments.push(segment.to_owned());
    }

    if let Some(first) = segments.first()
        && first.eq_ignore_ascii_case(".well-known")
    {
        return PathVerdict::WellKnownStrict404;
    }

    // Refuse hidden dotfiles/directories (for example `/.env`, `/.git/config`).
    if segments.iter().any(|segment| segment.starts_with('.')) {
        return PathVerdict::Forbidden;
    }

    PathVerdict::Segments(segments)
}

/// Parses `Accept-Encoding` into preferred encodings ordered from highest quality to lowest.
/// Encodings with `q=0` are excluded; identity is always appended as fallback.
pub fn negotiate_encodings(accept_encoding: Option<&str>) -> Vec<ContentEncoding> {
    let Some(raw) = accept_encoding else {
        return vec![ContentEncoding::Identity];
    };
    if raw.is_empty() || raw.len() > MAX_ACCEPT_ENCODING_BYTES {
        return vec![ContentEncoding::Identity];
    }

    let mut br_q: Option<u16> = None;
    let mut gzip_q: Option<u16> = None;
    let mut wildcard_q: Option<u16> = None;

    for part in raw.split(',') {
        let trimmed = part.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut pieces = trimmed.split(';');
        let token = pieces.next().unwrap_or_default().trim();
        let mut q_milli: u16 = 1_000;
        let mut valid = true;
        for param in pieces {
            let param = param.trim();
            if param.is_empty() {
                continue;
            }
            if let Some((k, v)) = param.split_once('=')
                && k.trim().eq_ignore_ascii_case("q")
            {
                match parse_qvalue_milli(v.trim()) {
                    Some(q) => q_milli = q,
                    None => {
                        valid = false;
                        break;
                    }
                }
            }
        }
        if !valid {
            continue;
        }
        if token.eq_ignore_ascii_case("br") {
            br_q = Some(q_milli);
        } else if token.eq_ignore_ascii_case("gzip") || token.eq_ignore_ascii_case("x-gzip") {
            gzip_q = Some(q_milli);
        } else if token == "*" {
            wildcard_q = Some(q_milli);
        }
    }

    let resolved_br = br_q.or(wildcard_q).unwrap_or(0);
    let resolved_gzip = gzip_q.or(wildcard_q).unwrap_or(0);

    let mut ranked: Vec<(u16, u8, ContentEncoding)> = Vec::with_capacity(3);
    if resolved_br > 0 {
        ranked.push((resolved_br, 2, ContentEncoding::Brotli));
    }
    if resolved_gzip > 0 {
        ranked.push((resolved_gzip, 1, ContentEncoding::Gzip));
    }
    ranked.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));

    let mut result: Vec<ContentEncoding> = ranked.into_iter().map(|(_, _, enc)| enc).collect();
    result.push(ContentEncoding::Identity);
    result
}

fn parse_qvalue_milli(raw: &str) -> Option<u16> {
    if raw.is_empty() || raw.len() > 5 {
        return None;
    }
    if let Some((whole, frac)) = raw.split_once('.') {
        if frac.is_empty() || frac.len() > 3 || !frac.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        match whole {
            "0" => {
                let mut val = 0u16;
                let mut mult = 100u16;
                for b in frac.bytes() {
                    val += u16::from(b - b'0') * mult;
                    mult /= 10;
                }
                Some(val)
            }
            "1" => {
                if frac.bytes().all(|b| b == b'0') {
                    Some(1_000)
                } else {
                    None
                }
            }
            _ => None,
        }
    } else {
        match raw {
            "0" => Some(0),
            "1" => Some(1_000),
            _ => None,
        }
    }
}

fn content_type_for_path(path: &Path) -> &'static str {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or_default();
    match ext.to_ascii_lowercase().as_str() {
        "html" | "htm" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" => "application/json; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "ico" => "image/x-icon",
        "woff2" => "font/woff2",
        "woff" => "font/woff",
        "wasm" => "application/wasm",
        "txt" => "text/plain; charset=utf-8",
        "map" => "application/json; charset=utf-8",
        _ => "application/octet-stream",
    }
}

fn cache_control_for(segments: &[String], is_spa_fallback: bool) -> &'static str {
    if is_spa_fallback || segments.is_empty() || segments.last().is_some_and(|s| s.eq_ignore_ascii_case("index.html")) {
        return "no-cache";
    }
    if segments.first().is_some_and(|s| s == "assets") {
        return "public, max-age=31536000, immutable";
    }
    "no-cache"
}

fn has_file_extension(segments: &[String]) -> bool {
    segments.last().is_some_and(|seg| seg.contains('.'))
}

enum OpenAssetError {
    NotFound,
    SymlinkOrEscape,
    TooLarge,
    Io,
}

fn open_no_follow<P: ReadProof>(proof: &P, path: &Path) -> std::io::Result<File> {
    #[cfg(unix)]
    {
        File::open_with_flags(proof, path, libc::O_NOFOLLOW)
    }
    #[cfg(not(unix))]
    {
        File::open(proof, path)
    }
}

/// Validates every component under `canonical_root` against symlinks and reads up to `max_file_bytes`.
fn read_verified_file<P: ReadProof>(
    proof: &P,
    canonical_root: &Path,
    rel_segments: &[String],
    suffix: Option<&str>,
    max_file_bytes: u64,
) -> Result<Vec<u8>, OpenAssetError> {
    if rel_segments.is_empty() {
        return Err(OpenAssetError::NotFound);
    }

    let mut current = canonical_root.to_path_buf();
    let last_idx = rel_segments.len() - 1;
    for (idx, seg) in rel_segments.iter().enumerate() {
        let name = if idx == last_idx {
            match suffix {
                Some(ext) => format!("{seg}{ext}"),
                None => seg.clone(),
            }
        } else {
            seg.clone()
        };
        let mut comps = Path::new(&name).components();
        match (comps.next(), comps.next()) {
            (Some(Component::Normal(_)), None) => {}
            _ => return Err(OpenAssetError::SymlinkOrEscape),
        }
        current.push(&name);
        let meta = match easyhub_fsio::symlink_metadata(proof, &current) {
            Ok(meta) => meta,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Err(OpenAssetError::NotFound),
            Err(_) => return Err(OpenAssetError::Io),
        };
        if meta.file_type().is_symlink() {
            return Err(OpenAssetError::SymlinkOrEscape);
        }
        if idx < last_idx && !meta.is_dir() {
            return Err(OpenAssetError::NotFound);
        }
        if idx == last_idx && !meta.is_file() {
            return Err(OpenAssetError::NotFound);
        }
    }

    let canonical_target = match easyhub_fsio::canonicalize(proof, &current) {
        Ok(path) => path,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Err(OpenAssetError::NotFound),
        Err(_) => return Err(OpenAssetError::Io),
    };
    if !canonical_target.starts_with(canonical_root) {
        return Err(OpenAssetError::SymlinkOrEscape);
    }

    let file = match open_no_follow(proof, &current) {
        Ok(file) => file,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Err(OpenAssetError::NotFound),
        #[cfg(unix)]
        Err(err) if err.raw_os_error() == Some(libc::ELOOP) => return Err(OpenAssetError::SymlinkOrEscape),
        Err(_) => return Err(OpenAssetError::Io),
    };

    let meta = file.metadata(proof).map_err(|_| OpenAssetError::Io)?;
    if !meta.is_file() {
        return Err(OpenAssetError::NotFound);
    }
    if meta.len() > max_file_bytes {
        return Err(OpenAssetError::TooLarge);
    }

    let capacity = usize::try_from(meta.len()).unwrap_or(0);
    let mut buf = Vec::with_capacity(capacity);
    let read_limit = max_file_bytes.saturating_add(1);
    file.take(read_limit).read_to_end(&mut buf).map_err(|_| OpenAssetError::Io)?;
    if (buf.len() as u64) > max_file_bytes {
        return Err(OpenAssetError::TooLarge);
    }
    Ok(buf)
}

fn try_serve_asset<P: ReadProof>(
    proof: &P,
    canonical_root: &Path,
    segments: &[String],
    encodings: &[ContentEncoding],
    max_file_bytes: u64,
    method: HttpMethod,
    is_spa_fallback: bool,
) -> Result<StaticHttpResponse, OpenAssetError> {
    let mut saw_symlink_escape = false;
    let mut saw_too_large = false;

    for &encoding in encodings {
        match read_verified_file(proof, canonical_root, segments, encoding.file_suffix(), max_file_bytes) {
            Ok(bytes) => {
                let logical_name = segments.last().map_or("index.html", String::as_str);
                let content_type = content_type_for_path(Path::new(logical_name));
                let cache_control = cache_control_for(segments, is_spa_fallback);
                let content_length = bytes.len();
                let body = match method {
                    HttpMethod::Get => bytes,
                    HttpMethod::Head => Vec::new(),
                };
                return Ok(StaticHttpResponse {
                    status: 200,
                    reason: "OK",
                    content_type,
                    content_encoding: match encoding {
                        ContentEncoding::Identity => None,
                        ContentEncoding::Gzip => Some(ContentEncoding::Gzip),
                        ContentEncoding::Brotli => Some(ContentEncoding::Brotli),
                    },
                    cache_control,
                    allow: None,
                    www_authenticate: None,
                    content_length,
                    body,
                });
            }
            Err(OpenAssetError::NotFound) => continue,
            Err(OpenAssetError::SymlinkOrEscape) => {
                // Fail closed immediately if any requested file or pre-compressed sidecar is a symlink.
                saw_symlink_escape = true;
                break;
            }
            Err(OpenAssetError::TooLarge) => {
                saw_too_large = true;
                break;
            }
            Err(OpenAssetError::Io) => return Err(OpenAssetError::Io),
        }
    }

    if saw_symlink_escape {
        return Err(OpenAssetError::SymlinkOrEscape);
    }
    if saw_too_large {
        return Err(OpenAssetError::TooLarge);
    }
    Err(OpenAssetError::NotFound)
}

/// Pure request handler operating on a canonicalized root directory using `ReadProof`.
pub fn handle_static_request<P: ReadProof>(proof: &P, canonical_root: &Path, config: &StaticWebUiConfig, request: &StaticHttpRequest) -> StaticHttpResponse {
    let method = match request.method.as_str() {
        "GET" => HttpMethod::Get,
        "HEAD" => HttpMethod::Head,
        _ => {
            let mut resp = StaticHttpResponse::plain(405, "Method Not Allowed", "method not allowed");
            resp.allow = Some("GET, HEAD");
            return resp;
        }
    };

    if config.validate().is_err() {
        let mut resp = StaticHttpResponse::plain(500, "Internal Server Error", "server misconfigured");
        if method == HttpMethod::Head {
            resp.body.clear();
        }
        return resp;
    }

    let verdict = classify_request_path(&request.target);

    // Always answer /.well-known/* with strict 404 before SPA fallback or file access.
    if verdict == PathVerdict::WellKnownStrict404 {
        let mut resp = StaticHttpResponse::plain(404, "Not Found", "not found");
        if method == HttpMethod::Head {
            resp.body.clear();
        }
        return resp;
    }

    if let Some(expected_token) = config.auth_token.as_deref()
        && !verify_bearer(request.authorization.as_deref(), expected_token)
    {
        let mut resp = StaticHttpResponse::plain(401, "Unauthorized", "unauthorized");
        resp.www_authenticate = Some("Bearer");
        if method == HttpMethod::Head {
            resp.body.clear();
        }
        return resp;
    }

    let segments = match verdict {
        PathVerdict::Segments(segments) => segments,
        PathVerdict::WellKnownStrict404 => {
            let mut resp = StaticHttpResponse::plain(404, "Not Found", "not found");
            if method == HttpMethod::Head {
                resp.body.clear();
            }
            return resp;
        }
        PathVerdict::BadRequest => {
            let mut resp = StaticHttpResponse::plain(400, "Bad Request", "bad request");
            if method == HttpMethod::Head {
                resp.body.clear();
            }
            return resp;
        }
        PathVerdict::Forbidden => {
            let mut resp = StaticHttpResponse::plain(403, "Forbidden", "forbidden");
            if method == HttpMethod::Head {
                resp.body.clear();
            }
            return resp;
        }
    };

    let encodings = negotiate_encodings(request.accept_encoding.as_deref());
    let target_segments = if segments.is_empty() { vec!["index.html".to_owned()] } else { segments.clone() };

    match try_serve_asset(proof, canonical_root, &target_segments, &encodings, config.max_file_bytes, method, false) {
        Ok(resp) => resp,
        Err(OpenAssetError::SymlinkOrEscape) => {
            let mut resp = StaticHttpResponse::plain(403, "Forbidden", "forbidden");
            if method == HttpMethod::Head {
                resp.body.clear();
            }
            resp
        }
        Err(OpenAssetError::TooLarge) => {
            let mut resp = StaticHttpResponse::plain(413, "Payload Too Large", "static asset exceeds size cap");
            if method == HttpMethod::Head {
                resp.body.clear();
            }
            resp
        }
        Err(OpenAssetError::Io) => {
            let mut resp = StaticHttpResponse::plain(500, "Internal Server Error", "internal error");
            if method == HttpMethod::Head {
                resp.body.clear();
            }
            resp
        }
        Err(OpenAssetError::NotFound) => {
            let eligible_for_spa =
                config.spa_fallback && !segments.is_empty() && !segments.first().is_some_and(|s| s == "assets") && !has_file_extension(&segments);
            if eligible_for_spa {
                let index = vec!["index.html".to_owned()];
                match try_serve_asset(proof, canonical_root, &index, &encodings, config.max_file_bytes, method, true) {
                    Ok(resp) => return resp,
                    Err(OpenAssetError::SymlinkOrEscape) => {
                        let mut resp = StaticHttpResponse::plain(403, "Forbidden", "forbidden");
                        if method == HttpMethod::Head {
                            resp.body.clear();
                        }
                        return resp;
                    }
                    Err(OpenAssetError::TooLarge) => {
                        let mut resp = StaticHttpResponse::plain(413, "Payload Too Large", "static asset exceeds size cap");
                        if method == HttpMethod::Head {
                            resp.body.clear();
                        }
                        return resp;
                    }
                    Err(OpenAssetError::NotFound | OpenAssetError::Io) => {}
                }
            }
            let mut resp = StaticHttpResponse::plain(404, "Not Found", "not found");
            if method == HttpMethod::Head {
                resp.body.clear();
            }
            resp
        }
    }
}

fn is_http_tchar(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'!' | b'#' | b'$' | b'%' | b'&' | b'\'' | b'*' | b'+' | b'-' | b'.' | b'^' | b'_' | b'`' | b'|' | b'~')
}

fn read_http_request(stream: &TcpStream) -> Option<StaticHttpRequest> {
    let mut reader = BufReader::new(stream);
    let mut head_bytes = 0usize;
    let mut next_line = |reader: &mut BufReader<&TcpStream>| -> Option<String> {
        let mut line = String::new();
        let remaining = MAX_HTTP_HEAD_BYTES.checked_sub(head_bytes)?;
        let read = reader.by_ref().take((remaining + 1) as u64).read_line(&mut line).ok()?;
        head_bytes = head_bytes.saturating_add(read);
        if head_bytes > MAX_HTTP_HEAD_BYTES || read == 0 {
            return None;
        }
        let stripped = line.strip_suffix("\r\n")?;
        if stripped.contains('\r') || stripped.contains('\n') {
            return None;
        }
        Some(stripped.to_owned())
    };

    let request_line = next_line(&mut reader)?;
    let mut parts = request_line.split(' ');
    let (Some(method), Some(target), Some(version), None) = (parts.next(), parts.next(), parts.next(), parts.next()) else {
        return None;
    };
    if !matches!(version, "HTTP/1.1" | "HTTP/1.0") || method.is_empty() || target.is_empty() {
        return None;
    }

    let mut accept_encoding: Option<String> = None;
    let mut authorization: Option<String> = None;
    loop {
        let line = next_line(&mut reader)?;
        if line.is_empty() {
            break;
        }
        let (name, value) = line.split_once(':')?;
        // RFC 9110 §5.1: no whitespace is allowed between field-name and ':'.
        if name.is_empty() || !name.bytes().all(is_http_tchar) {
            return None;
        }
        let value_trimmed = value.trim();
        if name.eq_ignore_ascii_case("accept-encoding") {
            match &mut accept_encoding {
                None => accept_encoding = Some(value_trimmed.to_owned()),
                Some(existing) => {
                    if existing.len().saturating_add(2).saturating_add(value_trimmed.len()) <= MAX_ACCEPT_ENCODING_BYTES {
                        existing.push_str(", ");
                        existing.push_str(value_trimmed);
                    }
                }
            }
        } else if name.eq_ignore_ascii_case("authorization") {
            // Fail closed on duplicate Authorization headers to prevent proxy/daemon auth ambiguity.
            if authorization.is_some() {
                return None;
            }
            authorization = Some(value_trimmed.to_owned());
        }
    }

    Some(StaticHttpRequest { method: method.to_owned(), target: target.to_owned(), accept_encoding, authorization })
}

struct SharedState {
    config: StaticWebUiConfig,
    canonical_root: PathBuf,
    active: AtomicUsize,
}

/// Running embedded HTTP/1.1 static Web UI server. Dropping it stops the listener cleanly.
pub struct StaticWebUiServer {
    local_addr: SocketAddr,
    shutdown: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl StaticWebUiServer {
    pub fn start(config: StaticWebUiConfig) -> Result<Self, StaticWebUiError> {
        config.validate()?;
        let canonical_root = easyhub_fsio::canonicalize(&Unlaned, &config.root_dir)
            .map_err(|err| StaticWebUiError::InvalidRootDir(format!("{}: {err}", config.root_dir.display())))?;
        if !easyhub_fsio::is_dir(&Unlaned, &canonical_root) {
            return Err(StaticWebUiError::InvalidRootDir(format!("{} is not a directory", canonical_root.display())));
        }

        let listener = TcpListener::bind(config.bind_addr).map_err(StaticWebUiError::Bind)?;
        let local_addr = listener.local_addr().map_err(StaticWebUiError::Bind)?;
        let shutdown = Arc::new(AtomicBool::new(false));
        let shared = Arc::new(SharedState { config, canonical_root, active: AtomicUsize::new(0) });

        let thread = std::thread::Builder::new()
            .name("easyhub-web-ui".into())
            .spawn({
                let shutdown = Arc::clone(&shutdown);
                move || accept_loop(&listener, &shared, &shutdown)
            })
            .map_err(StaticWebUiError::Bind)?;

        Ok(Self { local_addr, shutdown, thread: Some(thread) })
    }

    pub fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }
}

impl Drop for StaticWebUiServer {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::SeqCst);
        let wake_addr = match self.local_addr {
            SocketAddr::V4(v4) if v4.ip().is_unspecified() => SocketAddr::from(([127, 0, 0, 1], v4.port())),
            SocketAddr::V6(v6) if v6.ip().is_unspecified() => SocketAddr::from((std::net::Ipv6Addr::LOCALHOST, v6.port())),
            other => other,
        };
        let _ = TcpStream::connect_timeout(&wake_addr, Duration::from_millis(200));
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

struct ActiveGuard(Arc<SharedState>);

impl Drop for ActiveGuard {
    fn drop(&mut self) {
        self.0.active.fetch_sub(1, Ordering::AcqRel);
    }
}

fn accept_loop(listener: &TcpListener, shared: &Arc<SharedState>, shutdown: &AtomicBool) {
    for incoming in listener.incoming() {
        if shutdown.load(Ordering::SeqCst) {
            break;
        }
        let Ok(mut stream) = incoming else {
            continue;
        };
        if shared.active.fetch_add(1, Ordering::AcqRel) >= MAX_CONCURRENT_CONNECTIONS {
            shared.active.fetch_sub(1, Ordering::AcqRel);
            let _ = stream.set_write_timeout(Some(Duration::from_millis(500)));
            let _ = StaticHttpResponse::plain(503, "Service Unavailable", "busy").write_to(&mut stream);
            continue;
        }
        let guard = ActiveGuard(Arc::clone(shared));
        let spawn_result = std::thread::Builder::new().name("easyhub-web-ui-conn".into()).spawn(move || {
            let _guard = guard;
            serve_connection(stream, &_guard.0);
        });
        if spawn_result.is_err() {
            // `guard` was moved into the closure and dropped on Err, automatically decrementing `active`.
            continue;
        }
    }
}

fn serve_connection(mut stream: TcpStream, shared: &SharedState) {
    let _ = stream.set_read_timeout(Some(HTTP_IO_TIMEOUT));
    let _ = stream.set_write_timeout(Some(HTTP_IO_TIMEOUT));
    let response = match read_http_request(&stream) {
        Some(req) => handle_static_request(&Unlaned, &shared.canonical_root, &shared.config, &req),
        None => StaticHttpResponse::plain(400, "Bad Request", "malformed request"),
    };
    let _ = response.write_to(&mut stream);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup_fixture() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("web");
        easyhub_fsio::create_dir_all(&Unlaned, root.join("assets")).unwrap();
        easyhub_fsio::create_dir_all(&Unlaned, root.join(".well-known")).unwrap();

        easyhub_fsio::write(&Unlaned, root.join("index.html"), b"<html>index</html>").unwrap();
        easyhub_fsio::write(&Unlaned, root.join("index.html.br"), b"BR_INDEX").unwrap();
        easyhub_fsio::write(&Unlaned, root.join("index.html.gz"), b"GZ_INDEX").unwrap();
        easyhub_fsio::write(&Unlaned, root.join("assets/app.js"), b"console.log('raw');").unwrap();
        easyhub_fsio::write(&Unlaned, root.join("assets/app.js.br"), b"BR_JS").unwrap();
        easyhub_fsio::write(&Unlaned, root.join("assets/app.js.gz"), b"GZ_JS").unwrap();
        easyhub_fsio::write(&Unlaned, root.join("assets/only-gz.css"), b"body{}").unwrap();
        easyhub_fsio::write(&Unlaned, root.join("assets/only-gz.css.gz"), b"GZ_CSS").unwrap();
        // Real file inside /.well-known must STILL return strict 404.
        easyhub_fsio::write(&Unlaned, root.join(".well-known/security.txt"), b"Contact: none").unwrap();
        easyhub_fsio::write(&Unlaned, root.join(".env"), b"SECRET=1").unwrap();
        // Secret file outside root.
        easyhub_fsio::write(&Unlaned, dir.path().join("outside.txt"), b"OUTSIDE_SECRET").unwrap();

        let canonical_root = easyhub_fsio::canonicalize(&Unlaned, &root).unwrap();
        (dir, canonical_root)
    }

    fn req(method: &str, target: &str, accept_encoding: Option<&str>, authorization: Option<&str>) -> StaticHttpRequest {
        StaticHttpRequest {
            method: method.to_owned(),
            target: target.to_owned(),
            accept_encoding: accept_encoding.map(str::to_owned),
            authorization: authorization.map(str::to_owned),
        }
    }

    #[test]
    fn negotiates_precompressed_br_and_gz_with_q_values() {
        let (_dir, root) = setup_fixture();
        let cfg = StaticWebUiConfig::loopback(root.clone(), 0);

        let br = handle_static_request(&Unlaned, &root, &cfg, &req("GET", "/assets/app.js", Some("gzip, br"), None));
        assert_eq!(br.status, 200);
        assert_eq!(br.content_type, "text/javascript; charset=utf-8");
        assert_eq!(br.content_encoding, Some(ContentEncoding::Brotli));
        assert_eq!(br.cache_control, "public, max-age=31536000, immutable");
        assert_eq!(br.body, b"BR_JS");

        let gz_preferred = handle_static_request(&Unlaned, &root, &cfg, &req("GET", "/assets/app.js", Some("gzip;q=1.0, br;q=0.5"), None));
        assert_eq!(gz_preferred.status, 200);
        assert_eq!(gz_preferred.content_encoding, Some(ContentEncoding::Gzip));
        assert_eq!(gz_preferred.body, b"GZ_JS");

        let br_disabled = handle_static_request(&Unlaned, &root, &cfg, &req("GET", "/assets/app.js", Some("br;q=0, gzip;q=0.8"), None));
        assert_eq!(br_disabled.content_encoding, Some(ContentEncoding::Gzip));
        assert_eq!(br_disabled.body, b"GZ_JS");

        let fallback_to_gz = handle_static_request(&Unlaned, &root, &cfg, &req("GET", "/assets/only-gz.css", Some("br, gzip"), None));
        assert_eq!(fallback_to_gz.status, 200);
        assert_eq!(fallback_to_gz.content_type, "text/css; charset=utf-8");
        assert_eq!(fallback_to_gz.content_encoding, Some(ContentEncoding::Gzip));
        assert_eq!(fallback_to_gz.body, b"GZ_CSS");

        let identity = handle_static_request(&Unlaned, &root, &cfg, &req("GET", "/assets/app.js", None, None));
        assert_eq!(identity.content_encoding, None);
        assert_eq!(identity.body, b"console.log('raw');");
    }

    #[test]
    fn well_known_always_returns_strict_404_never_spa_fallback() {
        let (_dir, root) = setup_fixture();
        let cfg = StaticWebUiConfig::loopback(root.clone(), 0);

        for path in ["/.well-known", "/.well-known/", "/.well-known/security.txt", "/.well-known/acme-challenge/tok", "/.WELL-KNOWN/foo"] {
            let resp = handle_static_request(&Unlaned, &root, &cfg, &req("GET", path, Some("br, gzip"), None));
            assert_eq!(resp.status, 404, "expected strict 404 for {path}");
            assert_ne!(resp.body, b"<html>index</html>");
            assert_ne!(resp.body, b"BR_INDEX");
        }
    }

    #[test]
    fn blocks_path_traversal_control_chars_and_dotfiles() {
        let (_dir, root) = setup_fixture();
        let cfg = StaticWebUiConfig::loopback(root.clone(), 0);

        let forbidden_paths = ["/../outside.txt", "/assets/../../outside.txt", "/%2e%2e/outside.txt", "/%2e%2e%2foutside.txt", "/.env", "/assets/.hidden"];
        for path in forbidden_paths {
            let resp = handle_static_request(&Unlaned, &root, &cfg, &req("GET", path, None, None));
            assert_eq!(resp.status, 403, "expected 403 for {path}");
        }

        let bad_request_paths = ["/foo\\bar", "/foo%5cbar", "/foo%00bar", "/foo%0abar", "/bad%ZZencoding", "no-leading-slash"];
        for path in bad_request_paths {
            let resp = handle_static_request(&Unlaned, &root, &cfg, &req("GET", path, None, None));
            assert_eq!(resp.status, 400, "expected 400 for {path}");
        }
    }

    #[test]
    fn blocks_symlinks_including_precompressed_sidecars() {
        let (dir, root) = setup_fixture();
        let cfg = StaticWebUiConfig::loopback(root.clone(), 0);

        let escape_link = root.join("escape.txt");
        if easyhub_fsio::symlink_file(&Unlaned, dir.path().join("outside.txt"), &escape_link).is_ok() {
            let resp = handle_static_request(&Unlaned, &root, &cfg, &req("GET", "/escape.txt", None, None));
            assert_eq!(resp.status, 403);

            // Symlinked .br sidecar for a real file must also fail closed.
            easyhub_fsio::write(&Unlaned, root.join("safe.js"), b"safe").unwrap();
            easyhub_fsio::symlink_file(&Unlaned, dir.path().join("outside.txt"), root.join("safe.js.br")).unwrap();
            let sidecar_resp = handle_static_request(&Unlaned, &root, &cfg, &req("GET", "/safe.js", Some("br"), None));
            assert_eq!(sidecar_resp.status, 403);
        }
    }

    #[test]
    fn enforces_spa_fallback_size_cap_and_non_loopback_auth() {
        let (_dir, root) = setup_fixture();
        let mut cfg = StaticWebUiConfig::loopback(root.clone(), 0);

        // Clean client route falls back to index.html (with .br negotiation).
        let spa = handle_static_request(&Unlaned, &root, &cfg, &req("GET", "/sessions/abc-123", Some("br"), None));
        assert_eq!(spa.status, 200);
        assert_eq!(spa.content_type, "text/html; charset=utf-8");
        assert_eq!(spa.content_encoding, Some(ContentEncoding::Brotli));
        assert_eq!(spa.cache_control, "no-cache");
        assert_eq!(spa.body, b"BR_INDEX");

        // Missing static asset with extension must NOT fall back to index.html.
        let missing_js = handle_static_request(&Unlaned, &root, &cfg, &req("GET", "/assets/missing.js", None, None));
        assert_eq!(missing_js.status, 404);

        // Oversized file returns 413 Payload Too Large.
        cfg.max_file_bytes = 8;
        let too_big = handle_static_request(&Unlaned, &root, &cfg, &req("GET", "/assets/app.js", None, None));
        assert_eq!(too_big.status, 413);

        // Non-loopback bind without token fails closed.
        let non_loopback_no_token = StaticWebUiConfig {
            root_dir: root.clone(),
            bind_addr: SocketAddr::from(([0, 0, 0, 0], 0)),
            auth_token: None,
            spa_fallback: true,
            max_file_bytes: MAX_STATIC_FILE_BYTES,
        };
        assert!(matches!(non_loopback_no_token.validate(), Err(StaticWebUiError::AuthTokenRequiredForNonLoopback(_))));

        // Weak token fails closed.
        let weak_token = StaticWebUiConfig {
            root_dir: root.clone(),
            bind_addr: SocketAddr::from(([0, 0, 0, 0], 0)),
            auth_token: Some("short".to_owned()),
            spa_fallback: true,
            max_file_bytes: MAX_STATIC_FILE_BYTES,
        };
        assert!(matches!(weak_token.validate(), Err(StaticWebUiError::WeakAuthToken)));
    }

    #[test]
    fn live_server_emits_security_headers_and_enforces_bearer_auth_and_head() {
        let (_dir, root) = setup_fixture();
        let token = "0123456789abcdef0123456789abcdef".to_owned();
        let cfg = StaticWebUiConfig {
            root_dir: root,
            bind_addr: SocketAddr::from(([127, 0, 0, 1], 0)),
            auth_token: Some(token.clone()),
            spa_fallback: true,
            max_file_bytes: MAX_STATIC_FILE_BYTES,
        };
        let server = StaticWebUiServer::start(cfg).unwrap();
        let addr = server.local_addr();

        let send_raw = |raw: &str| -> String {
            let mut stream = TcpStream::connect(addr).unwrap();
            stream.write_all(raw.as_bytes()).unwrap();
            let mut resp = String::new();
            stream.read_to_string(&mut resp).unwrap();
            resp
        };

        let unauth = send_raw("GET / HTTP/1.1\r\nHost: localhost\r\n\r\n");
        assert!(unauth.starts_with("HTTP/1.1 401 Unauthorized\r\n"));
        assert!(unauth.contains("WWW-Authenticate: Bearer\r\n"));

        let ok = send_raw(&format!("GET /assets/app.js HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {token}\r\nAccept-Encoding: br\r\n\r\n"));
        assert!(ok.starts_with("HTTP/1.1 200 OK\r\n"));
        assert!(ok.contains("Content-Encoding: br\r\n"));
        assert!(ok.contains("X-Content-Type-Options: nosniff\r\n"));
        assert!(ok.contains("X-Frame-Options: DENY\r\n"));
        assert!(ok.contains("Referrer-Policy: no-referrer\r\n"));
        assert!(ok.contains("Cross-Origin-Opener-Policy: same-origin\r\n"));
        assert!(ok.contains("Content-Security-Policy: "));
        assert!(ok.contains("Vary: Accept-Encoding\r\n"));
        assert!(ok.ends_with("\r\n\r\nBR_JS"));

        let head = send_raw(&format!("HEAD /assets/app.js HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {token}\r\nAccept-Encoding: br\r\n\r\n"));
        assert!(head.starts_with("HTTP/1.1 200 OK\r\n"));
        assert!(head.contains("Content-Length: 5\r\n"));
        assert!(head.ends_with("\r\n\r\n"));

        let well_known = send_raw("GET /.well-known/acme-challenge/x HTTP/1.1\r\nHost: localhost\r\n\r\n");
        assert!(well_known.starts_with("HTTP/1.1 404 Not Found\r\n"));

        // Multiple Accept-Encoding headers combine per RFC 9110 §5.3.
        let combined_ae = send_raw(&format!(
            "GET /assets/app.js HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {token}\r\nAccept-Encoding: gzip\r\nAccept-Encoding: br\r\n\r\n"
        ));
        assert!(combined_ae.starts_with("HTTP/1.1 200 OK\r\n"));
        assert!(combined_ae.contains("Content-Encoding: br\r\n"));

        // Duplicate Authorization headers must fail closed with 400 Bad Request.
        let dup_auth =
            send_raw(&format!("GET /assets/app.js HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {token}\r\nAuthorization: Bearer wrong\r\n\r\n"));
        assert!(dup_auth.starts_with("HTTP/1.1 400 Bad Request\r\n"));

        // Whitespace before header colon must fail closed with 400 Bad Request.
        let space_before_colon = send_raw(&format!("GET /assets/app.js HTTP/1.1\r\nHost: localhost\r\nAuthorization : Bearer {token}\r\n\r\n"));
        assert!(space_before_colon.starts_with("HTTP/1.1 400 Bad Request\r\n"));

        // Invalid HTTP/1.x minor version must fail closed with 400 Bad Request.
        let bad_version = send_raw(&format!("GET /assets/app.js HTTP/1.9\r\nHost: localhost\r\nAuthorization: Bearer {token}\r\n\r\n"));
        assert!(bad_version.starts_with("HTTP/1.1 400 Bad Request\r\n"));

        drop(server);
    }

    #[test]
    fn direct_handler_refuses_unauthenticated_non_loopback_config() {
        let (_dir, root) = setup_fixture();
        let misconfigured = StaticWebUiConfig {
            root_dir: root.clone(),
            bind_addr: SocketAddr::from(([0, 0, 0, 0], 8787)),
            auth_token: None,
            spa_fallback: true,
            max_file_bytes: MAX_STATIC_FILE_BYTES,
        };
        let resp = handle_static_request(&Unlaned, &root, &misconfigured, &req("GET", "/assets/app.js", None, None));
        assert_eq!(resp.status, 500);
        assert_ne!(resp.body, b"console.log('raw');");
    }
}
