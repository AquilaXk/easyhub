//! What OCR needs on the machine, fetched on first use: the recognition program and each language's data.
//!
//! The program is a managed Tesseract 5 downloaded from the pinned release asset of the platform into
//! `<dataDir>/office/ocr/engine/<version>`, its sha256 verified. The language data is the gzipped `<lang>.traineddata` of
//! `@tesseract.js-data/<lang>/4.0.0_best_int` on the same CDN (or of a `langPath` the caller names), decompressed into
//! `<dataDir>/office/ocr/languages/<lang>.traineddata`, where the native engine reads them.

use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};
use std::time::Duration;

use easyhub_fsio::{ReadProof, WriteProof};
use easyhub_rt::{CancellationToken, LaneTokens};
use flate2::read::GzDecoder;
use sha2::{Digest, Sha256};

use super::lane_job;

/// The upper bound of what one archive may unpack to.
// WHY: bounds decompressed OCR engine and language payloads against gzip/zip bombs.
const MAX_UNPACKED_BYTES: u64 = 1 << 30;
// WHY: prevents stalled OCR engine or language downloads from hanging indefinitely.
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(120);
// WHY: bounds raw compressed OCR downloads buffered in memory before checksum verification.
const MAX_DOWNLOAD_BYTES: u64 = 256 * 1024 * 1024;
// WHY: bounds zip entry counts unpacked from an OCR engine archive.
const MAX_ZIP_ENTRIES: usize = 4_096;
// WHY: bounds concurrent OCR language downloads from a single `a+b+c` specification.
const MAX_LANGUAGES: usize = 16;

/// Pinned lowercase hex SHA-256 digests of `.traineddata.gz` archives fetched from the default CDN.
/// Languages without a pinned digest are refused fail-closed when `lang_path` is `None`.
pub const LANGUAGE_SHA256: &[(&str, &str)] = &[];
// WHY: default CDN root for pinned `@tesseract.js-data` language archives when no custom `lang_path` is supplied.
const DEFAULT_LANGUAGE_CDN_BASE: &str = "https://cdn.jsdelivr.net/npm/@tesseract.js-data";

/// How a release asset is packed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArchiveFormat {
    /// One gzipped file: the program itself.
    Gzip,
    /// A zip archive of the program and the libraries beside it.
    Zip,
}

/// One pinned release asset of the recognition program.
#[derive(Debug, Clone, Copy)]
pub struct EngineAsset {
    /// `win32-x64`, `linux-x64`, `darwin-arm64` ...
    pub platform: &'static str,
    pub url: &'static str,
    /// Lowercase hex sha256 of the downloaded file.
    pub sha256: &'static str,
    pub format: ArchiveFormat,
    /// The program, relative to the folder the asset unpacks into.
    pub executable: &'static str,
}

/// The release the assets below belong to; its folder under `engine/`.
pub const ENGINE_VERSION: &str = "5.5.1";

/// The pinned assets, one per platform. An asset is listed here only with the sha256 of the file published as a release
/// asset; a platform without one reports that OCR is unavailable there.
pub const ENGINE_ASSETS: &[EngineAsset] = &[];

/// `<os>-<arch>` as the release assets are named.
pub fn platform_key() -> String {
    let os = match std::env::consts::OS {
        "windows" => "win32",
        "macos" => "darwin",
        other => other,
    };
    let arch = match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        other => other,
    };
    format!("{os}-{arch}")
}

/// The asset of `platform`.
pub fn asset_for<'a>(assets: &'a [EngineAsset], platform: &str) -> Option<&'a EngineAsset> {
    assets.iter().find(|asset| asset.platform == platform)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

async fn download(url: &str) -> Result<Vec<u8>, String> {
    download_with_limits(url, DOWNLOAD_TIMEOUT, MAX_DOWNLOAD_BYTES).await
}

fn format_reqwest_error(url: &str, error: &reqwest::Error) -> String {
    if error.is_timeout() { format!("OCR download from {url} timed out") } else { error.to_string() }
}

async fn download_with_limits(url: &str, timeout: Duration, max_bytes: u64) -> Result<Vec<u8>, String> {
    let client = reqwest::Client::builder().timeout(timeout).build().map_err(|error| error.to_string())?;
    let mut response = client.get(url).send().await.map_err(|error| format_reqwest_error(url, &error))?;
    if !response.status().is_success() {
        return Err(format!("Network error while fetching {url}. Response code: {}", response.status().as_u16()));
    }
    if response.content_length().is_some_and(|declared| declared > max_bytes) {
        return Err(format!("OCR download from {url} exceeds the size limit ({max_bytes} bytes)"));
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|error| format_reqwest_error(url, &error))? {
        if (body.len() as u64).saturating_add(chunk.len() as u64) > max_bytes {
            return Err(format!("OCR download from {url} exceeds the size limit ({max_bytes} bytes)"));
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

fn gunzip_bounded(archive: &[u8], max_unpacked: u64, context: &str) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    GzDecoder::new(archive).take(max_unpacked.saturating_add(1)).read_to_end(&mut bytes).map_err(|error| format!("{context}: {error}"))?;
    if bytes.len() as u64 > max_unpacked {
        return Err(format!("{context}: unpacked size exceeds limit ({max_unpacked} bytes)"));
    }
    Ok(bytes)
}

/// A file of an unpacked asset: where it goes under the folder, its bytes, whether it is a program.
#[derive(Debug)]
struct Unpacked {
    path: PathBuf,
    bytes: Vec<u8>,
    program: bool,
}

fn unpack(asset: &EngineAsset, archive: &[u8]) -> Result<Vec<Unpacked>, String> {
    unpack_with_limits(asset, archive, MAX_ZIP_ENTRIES, MAX_UNPACKED_BYTES)
}

fn unpack_with_limits(asset: &EngineAsset, archive: &[u8], max_entries: usize, max_unpacked: u64) -> Result<Vec<Unpacked>, String> {
    match asset.format {
        ArchiveFormat::Gzip => {
            let bytes = gunzip_bounded(archive, max_unpacked, "The OCR engine archive is damaged")?;
            Ok(vec![Unpacked { path: PathBuf::from(asset.executable), bytes, program: true }])
        }
        ArchiveFormat::Zip => {
            let mut zip = zip::ZipArchive::new(Cursor::new(archive)).map_err(|error| format!("The OCR engine archive is damaged: {error}"))?;
            if zip.len() > max_entries {
                return Err(format!("The OCR engine archive exceeds entry count limit ({} > {max_entries})", zip.len()));
            }
            let mut files = Vec::new();
            let mut total = 0u64;
            for index in 0..zip.len() {
                let mut entry = zip.by_index(index).map_err(|error| format!("The OCR engine archive is damaged: {error}"))?;
                // A name that would leave the folder is not unpacked.
                let Some(path) = entry.enclosed_name() else { continue };
                if entry.is_dir() {
                    continue;
                }
                let remaining = max_unpacked.saturating_sub(total);
                if entry.size() > remaining {
                    return Err("The OCR engine archive unpacks to more than it may".to_owned());
                }
                let mut bytes = Vec::new();
                // Read remaining + 1 so forged zip headers cannot bypass the bound.
                (&mut entry)
                    .take(remaining.saturating_add(1))
                    .read_to_end(&mut bytes)
                    .map_err(|error| format!("The OCR engine archive is damaged: {error}"))?;
                if bytes.len() as u64 > remaining {
                    return Err("The OCR engine archive unpacks to more than it may".to_owned());
                }
                total = total.saturating_add(bytes.len() as u64);
                let program = path == Path::new(asset.executable);
                files.push(Unpacked { path, bytes, program });
            }
            if !files.iter().any(|file| file.program) {
                return Err(format!("The OCR engine archive has no {}", asset.executable));
            }
            Ok(files)
        }
    }
}

fn write_unpacked<P: WriteProof>(proof: &P, folder: &Path, files: &[Unpacked]) -> std::io::Result<()> {
    for file in files {
        let target = folder.join(&file.path);
        if let Some(parent) = target.parent() {
            easyhub_fsio::create_dir_all(proof, parent)?;
        }
        easyhub_fsio::write(proof, &target, &file.bytes)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if file.program {
                easyhub_fsio::set_permissions(proof, &target, std::fs::Permissions::from_mode(0o755))?;
            }
        }
    }
    Ok(())
}

/// The recognition program of this machine: where it is installed, or downloaded, verified and installed first.
/// `engine_root` is `<dataDir>/office/ocr/engine`.
pub async fn ensure_engine(
    lanes: &LaneTokens,
    engine_root: &Path,
    assets: &[EngineAsset],
    platform: &str,
    cancel: &CancellationToken,
) -> Result<PathBuf, String> {
    let Some(asset) = asset_for(assets, platform) else {
        return Err(format!("OCR is not available on this platform ({platform}): no OCR engine is published for it"));
    };
    let folder = engine_root.join(ENGINE_VERSION);
    let program = folder.join(asset.executable);
    let probe = program.clone();
    if lane_job(lanes.durability_io, cancel, move |lane| easyhub_fsio::is_file(lane, &probe)).await? {
        return Ok(program);
    }
    let archive = download(asset.url).await?;
    let expected = asset.sha256.to_ascii_lowercase();
    let asset = *asset;
    let unpacked = lane_job(lanes.cpu_bulk, cancel, move |_| {
        let actual = hex(&Sha256::digest(&archive));
        if actual != expected {
            return Err(format!("The OCR engine download does not match its pinned checksum (expected {expected}, got {actual})"));
        }
        unpack(&asset, &archive)
    })
    .await??;
    let staging = engine_root.join(format!("{ENGINE_VERSION}.staging-{}", uuid::Uuid::new_v4()));
    let (stage, publish, final_program) = (staging.clone(), folder.clone(), program.clone());
    lane_job(lanes.durability_io, cancel, move |lane| publish_unpacked(lane, &stage, &publish, &final_program, &unpacked)).await??;
    Ok(program)
}

/// Writes the unpacked program into `stage` and renames it to `publish`; another call that published first has done the
/// same work, so its program stands. `stage` is gone afterwards.
fn publish_unpacked<P: WriteProof>(proof: &P, stage: &Path, publish: &Path, program: &Path, unpacked: &[Unpacked]) -> Result<(), String> {
    let written = easyhub_fsio::create_dir_all(proof, stage).and_then(|()| write_unpacked(proof, stage, unpacked));
    let published = written.and_then(|()| {
        if easyhub_fsio::is_file(proof, program) {
            return Ok(());
        }
        easyhub_fsio::rename(proof, stage, publish)
    });
    let result = match published {
        Ok(()) => Ok(()),
        Err(_) if easyhub_fsio::is_file(proof, program) => Ok(()),
        Err(error) => Err(format!("The OCR engine could not be installed: {error}")),
    };
    if easyhub_fsio::exists(proof, stage).unwrap_or(false) {
        let _ = easyhub_fsio::remove_dir_all(proof, stage);
    }
    result
}

/// The languages of `languages` (`eng+kor`), each once, failing closed as soon as distinct names exceed `max_languages`.
fn language_names_bounded(languages: &str, max_languages: usize) -> Result<Vec<&str>, String> {
    let mut names: Vec<&str> = Vec::with_capacity(max_languages.min(16));
    for name in languages.split('+') {
        if !names.contains(&name) {
            if names.len() >= max_languages {
                return Err(format!("Too many OCR languages requested (> {max_languages})"));
            }
            names.push(name);
        }
    }
    Ok(names)
}

/// A language name is what the engine names its data files by: letters, digits and underscores.
fn is_language_name(name: &str) -> bool {
    !name.is_empty() && name.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}

fn is_url(base: &str) -> bool {
    base.starts_with("http://") || base.starts_with("https://")
}

struct LanguageFetchConfig<'a> {
    cdn_base: &'a str,
    pins: &'a [(&'a str, &'a str)],
    max_download: u64,
    max_unpacked: u64,
}

/// The decompressed data of one language: from the CDN (or the URL `lang_path` names) or from a local folder.
async fn fetch_language(lanes: &LaneTokens, name: &str, lang_path: Option<&str>, cancel: &CancellationToken) -> Result<Vec<u8>, String> {
    let config =
        LanguageFetchConfig { cdn_base: DEFAULT_LANGUAGE_CDN_BASE, pins: LANGUAGE_SHA256, max_download: MAX_DOWNLOAD_BYTES, max_unpacked: MAX_UNPACKED_BYTES };
    fetch_language_with_config(lanes, name, lang_path, &config, cancel).await
}

async fn fetch_language_with_config(
    lanes: &LaneTokens,
    name: &str,
    lang_path: Option<&str>,
    config: &LanguageFetchConfig<'_>,
    cancel: &CancellationToken,
) -> Result<Vec<u8>, String> {
    let expected_sha = if lang_path.is_none() {
        let Some(sha) = config.pins.iter().find_map(|(lang, sha)| (*lang == name).then_some(*sha)) else {
            return Err(format!("OCR language '{name}' has no pinned SHA-256 checksum for CDN download"));
        };
        Some(sha.to_ascii_lowercase())
    } else {
        None
    };
    let file = format!("{name}.traineddata.gz");
    let max_download = config.max_download;
    let max_unpacked = config.max_unpacked;
    let data = match lang_path {
        Some(base) if !is_url(base) => {
            let path = Path::new(base).join(&file);
            let lang_name = name.to_owned();
            lane_job(lanes.durability_io, cancel, move |lane| -> Result<Vec<u8>, String> {
                let mut bytes = Vec::new();
                easyhub_fsio::File::open(lane, &path)
                    .and_then(|file| file.take(max_download.saturating_add(1)).read_to_end(&mut bytes))
                    .map_err(|error| error.to_string())?;
                if bytes.len() as u64 > max_download {
                    return Err(format!("OCR language '{lang_name}' file exceeds size limit ({max_download} bytes)"));
                }
                Ok(bytes)
            })
            .await??
        }
        Some(base) => download_with_limits(&format!("{}/{file}", base.trim_end_matches('/')), DOWNLOAD_TIMEOUT, max_download).await?,
        None => {
            download_with_limits(&format!("{}/{name}/4.0.0_best_int/{file}", config.cdn_base.trim_end_matches('/')), DOWNLOAD_TIMEOUT, max_download).await?
        }
    };
    let lang_name = name.to_owned();
    lane_job(lanes.cpu_bulk, cancel, move |_| {
        if let Some(expected) = expected_sha {
            let actual = hex(&Sha256::digest(&data));
            if actual != expected {
                return Err(format!("OCR language '{lang_name}' download does not match its pinned checksum (expected {expected}, got {actual})"));
            }
        }
        if !data.starts_with(&[0x1f, 0x8b]) {
            if data.len() as u64 > max_unpacked {
                return Err(format!("OCR language '{lang_name}' data exceeds size limit ({max_unpacked} bytes)"));
            }
            return Ok(data);
        }
        gunzip_bounded(&data, max_unpacked, &format!("OCR language '{lang_name}' archive is damaged"))
    })
    .await?
}

async fn ensure_language(lanes: LaneTokens, name: String, cache_path: PathBuf, lang_path: Option<String>, cancel: CancellationToken) -> Result<(), String> {
    if !is_language_name(&name) {
        return Err(format!("Invalid OCR language: {name}"));
    }
    let target = cache_path.join(format!("{name}.traineddata"));
    let probe = target.clone();
    if lane_job(lanes.durability_io, &cancel, move |lane| easyhub_fsio::is_file(lane, &probe)).await? {
        return Ok(());
    }
    let data = fetch_language(&lanes, &name, lang_path.as_deref(), &cancel).await?;
    // Written beside the file and renamed into place, so a reader never meets half a language.
    let partial = cache_path.join(format!("{name}.traineddata.{}.part", uuid::Uuid::new_v4()));
    lane_job(lanes.durability_io, &cancel, move |lane| -> Result<(), String> {
        let written = easyhub_fsio::write(lane, &partial, &data).and_then(|()| easyhub_fsio::rename(lane, &partial, &target));
        if written.is_err() {
            let _ = easyhub_fsio::remove_file(lane, &partial);
        }
        written.map_err(|error| format!("Failed to write {name}.traineddata to the cache: {error}"))
    })
    .await?
}

/// The data of every language of `languages` in `cache_path`, the missing ones downloaded together. A caller that
/// drops the future ends every download with it.
pub async fn ensure_languages(
    lanes: &LaneTokens,
    languages: &str,
    cache_path: &Path,
    lang_path: Option<&str>,
    cancel: &CancellationToken,
) -> Result<(), String> {
    let names = language_names_bounded(languages, MAX_LANGUAGES)?;
    let folder = cache_path.to_path_buf();
    lane_job(lanes.durability_io, cancel, move |lane| easyhub_fsio::create_dir_all(lane, &folder)).await?.map_err(|error| error.to_string())?;
    let mut downloads = tokio::task::JoinSet::new();
    for name in names {
        downloads.spawn(ensure_language(*lanes, name.to_owned(), cache_path.to_path_buf(), lang_path.map(str::to_owned), cancel.clone()));
    }
    while let Some(done) = downloads.join_next().await {
        done.map_err(|error| error.to_string())??;
    }
    Ok(())
}

/// The languages whose data is in the cache: the names before `.traineddata` or `.traineddata.gz`, in code-unit order.
pub fn cached_languages<P: ReadProof>(proof: &P, cache_path: &Path) -> Vec<String> {
    let Ok(entries) = easyhub_fsio::read_dir(proof, cache_path) else { return Vec::new() };
    let mut names: Vec<String> = entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            let stem = name.strip_suffix(".traineddata").or_else(|| name.strip_suffix(".traineddata.gz"))?;
            (!stem.is_empty()).then(|| stem.to_owned())
        })
        .collect();
    names.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
    names
}

/// Whether the program is installed already.
pub fn engine_installed<P: ReadProof>(proof: &P, engine_root: &Path, assets: &[EngineAsset], platform: &str) -> bool {
    asset_for(assets, platform).is_some_and(|asset| easyhub_fsio::is_file(proof, engine_root.join(ENGINE_VERSION).join(asset.executable)))
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    use super::*;

    fn gzip(bytes: &[u8]) -> Vec<u8> {
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        encoder.write_all(bytes).expect("encode gz");
        encoder.finish().expect("finish gz")
    }

    #[test]
    fn gunzip_and_unpack_fail_closed_instead_of_truncating() {
        let bomb = gzip(&vec![b'0'; 8192]);
        let err = gunzip_bounded(&bomb, 1024, "test").unwrap_err();
        assert!(err.contains("unpacked size exceeds limit"), "{err}");

        let asset = EngineAsset { platform: "test", url: "", sha256: "", format: ArchiveFormat::Gzip, executable: "tesseract" };
        let err = unpack_with_limits(&asset, &bomb, 16, 1024).unwrap_err();
        assert!(err.contains("unpacked size exceeds limit"), "{err}");

        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        for i in 0..4 {
            writer.start_file(format!("lib{i}.so"), opts).expect("start");
            writer.write_all(&vec![b'a'; 512]).expect("write");
        }
        writer.start_file("tesseract", opts).expect("start");
        writer.write_all(b"bin").expect("write");
        let zip_bytes = writer.finish().expect("finish").into_inner();
        let zip_asset = EngineAsset { format: ArchiveFormat::Zip, ..asset };
        let err = unpack_with_limits(&zip_asset, &zip_bytes, 2, 1024 * 1024).unwrap_err();
        assert!(err.contains("entry count limit"), "{err}");
        let err = unpack_with_limits(&zip_asset, &zip_bytes, 16, 1000).unwrap_err();
        assert!(err.contains("unpacks to more than it may"), "{err}");
    }

    #[tokio::test]
    async fn download_limits_enforce_size_cap_and_timeout_and_language_pins_fail_closed() {
        // 1. Oversized HTTP response (both Content-Length and streamed chunked body) fails closed.
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let server = tokio::spawn(async move {
            for _ in 0..3 {
                let Ok((mut socket, _)) = listener.accept().await else { break };
                tokio::spawn(async move {
                    let mut req = [0u8; 512];
                    let _ = socket.read(&mut req).await;
                    let req_str = String::from_utf8_lossy(&req);
                    if req_str.starts_with("GET /big ") {
                        let body = vec![b'x'; 2048];
                        let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                        let _ = socket.write_all(head.as_bytes()).await;
                        let _ = socket.write_all(&body).await;
                    } else if req_str.starts_with("GET /chunked ") {
                        let chunk = vec![b'y'; 2048];
                        let head = format!("HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n{:x}\r\n", chunk.len());
                        let _ = socket.write_all(head.as_bytes()).await;
                        let _ = socket.write_all(&chunk).await;
                        let _ = socket.write_all(b"\r\n0\r\n\r\n").await;
                    } else {
                        // Stall forever to trigger timeout.
                        easyhub_rt::time::sleep(Duration::from_secs(5)).await;
                    }
                });
            }
        });
        let err = download_with_limits(&format!("http://{addr}/big"), Duration::from_secs(5), 512).await.unwrap_err();
        assert!(err.contains("exceeds the size limit"), "{err}");
        let err = download_with_limits(&format!("http://{addr}/chunked"), Duration::from_secs(5), 512).await.unwrap_err();
        assert!(err.contains("exceeds the size limit"), "{err}");
        let err = download_with_limits(&format!("http://{addr}/stall"), Duration::from_millis(80), 4096).await.unwrap_err();
        assert!(err.to_ascii_lowercase().contains("timed out"), "{err}");
        server.abort();

        // 2. Default CDN path (lang_path == None): unpinned fails closed, SHA-256 mismatch fails closed, match succeeds, oversized gzip fails closed.
        let lanes = easyhub_rt::testing::tokens();
        let cancel = CancellationToken::new();
        let gz_bytes = gzip(b"traineddata");
        let good_sha = hex(&Sha256::digest(&gz_bytes));
        let bad_sha = "0".repeat(64);
        let cdn_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind cdn");
        let cdn_addr = cdn_listener.local_addr().expect("cdn addr");
        let cdn_payload = gz_bytes.clone();
        let cdn_server = tokio::spawn(async move {
            for _ in 0..3 {
                let Ok((mut socket, _)) = cdn_listener.accept().await else { break };
                let body = cdn_payload.clone();
                tokio::spawn(async move {
                    let mut req = [0u8; 512];
                    let _ = socket.read(&mut req).await;
                    let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                    let _ = socket.write_all(head.as_bytes()).await;
                    let _ = socket.write_all(&body).await;
                });
            }
        });
        let cdn_base = format!("http://{cdn_addr}");
        let unpinned = LanguageFetchConfig { cdn_base: &cdn_base, pins: &[], max_download: 4096, max_unpacked: 1024 };
        let err = fetch_language_with_config(&lanes, "eng", None, &unpinned, &cancel).await.unwrap_err();
        assert!(err.contains("no pinned SHA-256"), "{err}");
        let bad_pin = LanguageFetchConfig { cdn_base: &cdn_base, pins: &[("eng", bad_sha.as_str())], max_download: 4096, max_unpacked: 1024 };
        let err = fetch_language_with_config(&lanes, "eng", None, &bad_pin, &cancel).await.unwrap_err();
        assert!(err.contains("does not match its pinned checksum"), "{err}");
        let good_pin = LanguageFetchConfig { cdn_base: &cdn_base, pins: &[("eng", good_sha.as_str())], max_download: 4096, max_unpacked: 1024 };
        let ok = fetch_language_with_config(&lanes, "eng", None, &good_pin, &cancel).await.expect("pinned CDN match");
        assert_eq!(ok, b"traineddata");
        let tiny_unpacked = LanguageFetchConfig { max_unpacked: 4, ..good_pin };
        let err = fetch_language_with_config(&lanes, "eng", None, &tiny_unpacked, &cancel).await.unwrap_err();
        assert!(err.contains("unpacked size exceeds limit"), "{err}");
        cdn_server.abort();

        // 3. Custom local lang_path is not blocked by CDN pins, and local file read is still size-bounded.
        let dir = PathBuf::from(easyhub_testkit::target_tmpdir!()).join("ocr-install-bounds");
        if easyhub_testkit::exists(&dir) {
            easyhub_testkit::remove_dir_all(&dir);
        }
        easyhub_testkit::create_dir_all(&dir);
        easyhub_testkit::write(&dir.join("eng.traineddata.gz"), &gz_bytes);
        let dir_str = dir.to_string_lossy().into_owned();
        let ok = fetch_language_with_config(&lanes, "eng", Some(&dir_str), &bad_pin, &cancel).await.expect("custom local lang_path bypasses CDN pin");
        assert_eq!(ok, b"traineddata");
        let tiny_download = LanguageFetchConfig { max_download: 4, ..unpinned };
        let err = fetch_language_with_config(&lanes, "eng", Some(&dir_str), &tiny_download, &cancel).await.unwrap_err();
        assert!(err.contains("exceeds size limit"), "{err}");

        // 4. Language count cap rejects > MAX_LANGUAGES.
        let too_many = (0..=MAX_LANGUAGES).map(|i| format!("l{i}")).collect::<Vec<_>>().join("+");
        let err = ensure_languages(&lanes, &too_many, &dir, Some(&dir_str), &cancel).await.unwrap_err();
        assert!(err.contains("Too many OCR languages"), "{err}");
        easyhub_testkit::remove_dir_all(&dir);
    }
}
