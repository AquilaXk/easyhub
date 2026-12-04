//! The test build of `easyhubd skill-run` (feature `test-support`): tests/launch.rs puts it in launchers.
//! The interpreter of the transitional user-script variant comes from `EASYHUB_TEST_SKILL_INTERPRETER` and
//! `EASYHUB_TEST_SKILL_ENTRY`; without them a script that is not shipped is unavailable.

use std::path::PathBuf;
use std::process::ExitCode;

use easyhub_skill_scripts::UserScriptRuntime;

fn main() -> ExitCode {
    let runtime = match (std::env::var_os("EASYHUB_TEST_SKILL_INTERPRETER"), std::env::var_os("EASYHUB_TEST_SKILL_ENTRY")) {
        (Some(program), Some(entry)) => UserScriptRuntime::Interpreter { program: PathBuf::from(program), entry: PathBuf::from(entry), electron: false },
        _ => UserScriptRuntime::Unavailable { reason: "no interpreter is configured".to_owned() },
    };
    // The launchers start this program with the `skill-run` word, as they start `easyhubd`; it is not part of the script's arguments.
    easyhub_skill_scripts::skill_run(std::env::args_os().skip(2).collect(), runtime)
}
