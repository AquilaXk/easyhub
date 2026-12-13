//! Headless embedding model process.

use easyhub_rt::Backend;
use easyhub_services::memory::embed::engine::EmbedConfig;
use std::path::PathBuf;

pub fn run(cache_dir: PathBuf, model_id: String, ort_library: PathBuf, dtype: Option<String>) -> i32 {
    let (executors, tokens) = match crate::boot_executors() {
        Ok(booted) => booted,
        Err(error) => {
            eprintln!("embedding host executors: {error}");
            return 1;
        }
    };
    let config = EmbedConfig { cache_dir, model_id, ort_library, dtype, sessions: 1, lane: tokens.cpu_bulk, io_lane: tokens.maintenance_io };
    easyhub_services::memory::embed::host::serve(config, &executors.handle(easyhub_rt::TaskClass::Work), std::io::stdin().lock(), std::io::stdout().lock())
}
