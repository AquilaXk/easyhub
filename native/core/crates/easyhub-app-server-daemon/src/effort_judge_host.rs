//! `easyhubd effort-judge-host`: the process the effort judge's model runs in, so that a native fault
//! in ONNX Runtime ends this process and not the core (`easyhub-services` `effort_judge/host.rs`).
//! It serves requests on its stdin and stdout until the core closes them.

use std::path::PathBuf;

use easyhub_rt::Backend;
use easyhub_services::effort_judge::ModelConfig;
use easyhub_services::effort_judge::model::OrtRuntime;

/// Boots the executors (the model's threads run on the judge's thread token), loads the model and
/// serves. Answers the process's exit status.
pub fn run(dir: PathBuf, ort_library: PathBuf, explicit: bool) -> i32 {
    let (executors, tokens) = match crate::boot_executors() {
        Ok(booted) => booted,
        Err(error) => {
            eprintln!("easyhubd effort-judge-host: starting the executors: {error}");
            return 1;
        }
    };
    let config = ModelConfig { dir, explicit, ort_library: OrtRuntime::Library(ort_library) };
    easyhub_services::effort_judge::host::serve(
        &config,
        tokens.judge_thread,
        tokens.interactive_io,
        &executors.handle(easyhub_rt::TaskClass::Work),
        std::io::stdin().lock(),
        std::io::stdout().lock(),
    )
}
