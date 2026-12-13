//! Test-only fixture binary that runs `easyhub_codemode::worker::serve_stdio()` so integration
//! tests can exercise a real OS-sandboxed (`sandbox-exec` / Landlock / AppContainer) worker process.

fn main() -> std::process::ExitCode {
    easyhub_codemode::worker::serve_stdio()
}
