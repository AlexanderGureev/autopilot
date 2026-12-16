use std::process::Command;

pub(super) fn isolate(command: &mut Command) {
    command.env_clear().env("AUTOPILOT_ROLE", "executor");

    for name in ["PATH", "HOME"] {
        if let Some(value) = std::env::var_os(name) {
            command.env(name, value);
        }
    }
}
