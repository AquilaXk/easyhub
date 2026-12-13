//! Embedding model files in the transformers cache layout
//! (`<cache>/<model id>/<path>`): what counts as installed, and the install
//! that fetches what is missing or damaged from the Hugging Face Hub.

use easyhub_js::js_trim;
use std::path::{Path, PathBuf};

use tokio_util::sync::CancellationToken;

use crate::lane::in_lane;
use crate::memory::embed::config;
use crate::memory::embed::engine::EmbedConfig;
use crate::model_install::{DownloadError, InstallError, ProgressSink, Spec, download_once, fsio};
use easyhub_fsio::{IoLane, ReadProof};
use easyhub_rt::MaintenanceIo;

pub const HUB: &str = "https://huggingface.co";
const PROBE_BYTES: usize = 4096;
/// Largest model file accepted (the fp32 bge-m3 graph is about 2.3 GB).
const MAX_FILE_BYTES: u64 = 4 << 30;

pub struct RequiredFiles {
    /// The ONNX graph, relative to the model directory.
    pub graph: String,
}

pub fn required_files(config: &EmbedConfig) -> RequiredFiles {
    RequiredFiles { graph: config::graph_file(js_trim(&config.model_id), config.dtype.as_deref()) }
}

pub fn model_path(cache_dir: &Path, model_id: &str, file: &str) -> PathBuf {
    let mut path = cache_dir.to_path_buf();
    path.extend(model_id.split('/'));
    path.extend(file.split('/'));
    path
}

/// A file counts as present when its first bytes hold data: empty or
/// NUL-filled (a crash that committed the size but not the bytes) is absent.
pub(crate) fn holds_data<P: ReadProof>(lane: &P, path: &Path) -> bool {
    use std::io::Read;
    let Ok(mut file) = easyhub_fsio::File::open(lane, path) else { return false };
    let mut head = vec![0u8; PROBE_BYTES];
    let read = file.read(&mut head).unwrap_or(0);
    head[..read].iter().any(|byte| *byte != 0)
}

fn usable<P: ReadProof>(lane: &P, path: &Path) -> bool {
    if !holds_data(lane, path) {
        return false;
    }
    if path.extension().is_some_and(|ext| ext == "json") {
        return easyhub_fsio::read(lane, path).ok().is_some_and(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).is_ok());
    }
    true
}

fn weights_of(graph: &Path) -> PathBuf {
    PathBuf::from(format!("{}_data", graph.display()))
}

/// The first required file that is absent or damaged. Reads files: a lane-job body.
pub fn missing<P: ReadProof>(lane: &P, config: &EmbedConfig) -> Option<String> {
    let model_id = js_trim(&config.model_id);
    let graph = required_files(config).graph;
    for file in ["tokenizer.json", "tokenizer_config.json"] {
        if !usable(lane, &model_path(&config.cache_dir, model_id, file)) {
            return Some(file.to_owned());
        }
    }
    let graph_path = model_path(&config.cache_dir, model_id, &graph);
    if !holds_data(lane, &graph_path) {
        return Some(graph);
    }
    let weights = weights_of(&graph_path);
    (easyhub_fsio::exists(lane, &weights).unwrap_or(false) && !holds_data(lane, &weights)).then(|| format!("{graph}_data"))
}

pub fn installed<P: ReadProof>(lane: &P, config: &EmbedConfig) -> bool {
    missing(lane, config).is_none()
}

/// [`missing`] as a job on the config's I/O lane.
pub async fn missing_on(config: &EmbedConfig) -> Result<Option<String>, InstallError> {
    let owned = config.clone();
    in_lane(config.io_lane, move |proof| missing(proof, &owned)).await.map_err(InstallError::io)
}

async fn holds_data_on<L: IoLane>(lane: L, path: &Path) -> Result<bool, InstallError> {
    let path = path.to_owned();
    in_lane(lane, move |proof| holds_data(proof, &path)).await.map_err(InstallError::io)
}

async fn usable_on<L: IoLane>(lane: L, path: &Path) -> Result<bool, InstallError> {
    let path = path.to_owned();
    in_lane(lane, move |proof| usable(proof, &path)).await.map_err(InstallError::io)
}

/// Where model files are fetched from: the hub, and where the bytes and the cancel go.
pub struct Hub<'a> {
    pub lane: MaintenanceIo,
    /// The hub's origin ([`HUB`] outside tests).
    pub url: &'a str,
    pub progress: Option<&'a ProgressSink>,
    pub cancel: &'a CancellationToken,
}

impl Hub<'_> {
    /// One request, as Node's `download` (no retry); a non-ok answer fails with Node's text, except a 404 for an
    /// optional file, which leaves it absent.
    async fn download(&self, model_id: &str, file: &str, target: &Path, optional: bool) -> Result<(), InstallError> {
        let Hub { lane, url: hub, progress, cancel } = *self;
        let mut partial_name = target.file_name().unwrap_or_default().to_owned();
        partial_name.push(format!(".{}.part", std::process::id()));
        let partial = target.with_file_name(partial_name);
        let url = format!("{hub}/{model_id}/resolve/main/{file}");
        let label = format!("embedding model {model_id}/{file}");
        let spec = Spec { url: &url, dest: &partial, max_bytes: MAX_FILE_BYTES, expected_bytes: 0, label: &label, lane };
        match download_once(&spec, progress, cancel).await {
            Ok(_) => fsio::rename(lane, &partial, target).await.map_err(InstallError::io),
            Err(DownloadError::Http { status: 404, .. }) if optional => Ok(()),
            Err(DownloadError::Http { status, .. }) => Err(InstallError::Hub(format!("embedding model download failed: {model_id}/{file} HTTP {status}"))),
            Err(DownloadError::Cancelled) => Err(InstallError::Cancelled),
            Err(error) => Err(error.into()),
        }
    }
}

/// `ensureModelFile`: the local path of `file`, fetched first when absent or damaged.
pub async fn ensure_model_file(hub: &Hub<'_>, cache_dir: &Path, model_id: &str, file: &str) -> Result<PathBuf, InstallError> {
    let target = model_path(cache_dir, model_id, file);
    if !usable_on(hub.lane, &target).await? {
        hub.download(model_id, file, &target, false).await?;
    }
    Ok(target)
}

/// `ensureModelGraph`: the local path of an ONNX graph. Its external weights
/// (when the model publishes them) are fetched before it, so a present graph
/// implies its weights finished downloading; weights a crash left empty are
/// fetched again even when the graph is intact.
pub async fn ensure_model_graph(hub: &Hub<'_>, cache_dir: &Path, model_id: &str, file: &str) -> Result<PathBuf, InstallError> {
    let lane = hub.lane;
    let target = model_path(cache_dir, model_id, file);
    let weights = weights_of(&target);
    let graph_present = holds_data_on(lane, &target).await?;
    if !graph_present || (fsio::exists(lane, &weights).await.map_err(InstallError::io)? && !holds_data_on(lane, &weights).await?) {
        hub.download(model_id, &format!("{file}_data"), &weights, true).await?;
    }
    if !graph_present {
        hub.download(model_id, file, &target, false).await?;
    }
    Ok(target)
}

/// Fetches what is missing or damaged, in the embedding worker's order
/// (`embedding-worker.mjs`): the tokenizer files, then the graph.
pub async fn install(config: &EmbedConfig, hub: &str, progress: Option<&ProgressSink>, cancel: &CancellationToken) -> Result<(), InstallError> {
    let model_id = js_trim(&config.model_id);
    let hub = Hub { lane: config.io_lane, url: hub, progress, cancel };
    for file in ["tokenizer.json", "tokenizer_config.json"] {
        ensure_model_file(&hub, &config.cache_dir, model_id, file).await?;
    }
    ensure_model_graph(&hub, &config.cache_dir, model_id, &required_files(config).graph).await?;
    Ok(())
}
