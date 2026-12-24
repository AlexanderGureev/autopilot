use std::process::Command;

pub(super) fn isolate(command: &mut Command) {
    command
        .env_clear()
        .envs(crate::app::environment::inherited())
        .env("AUTOPILOT_ROLE", "executor");
}
