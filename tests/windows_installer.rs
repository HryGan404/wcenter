#![cfg(all(
    target_os = "windows",
    feature = "windows-test-runtime",
    debug_assertions
))]

#[path = "support/windows.rs"]
mod support;
use support::*;

use std::process::Command;

fn helper_binary() -> std::path::PathBuf {
    std::path::PathBuf::from(env!("CARGO_BIN_EXE_wcenter-installer"))
}

#[test]
fn installer_stop_action_quits_the_running_daemon_and_then_returns_success() {
    let instance = test_instance_id();
    let mut resident = spawn_resident(&instance);
    wait_until_control_ready(&mut resident, &instance);
    let install_dir = std::env::temp_dir().display().to_string();

    let helper = Command::new(helper_binary())
        .env("WCENTER_WINDOWS_CONTROL_STATE", &instance)
        .args([
            "--action",
            wcenter::platforms::windows::installer::HELPER_STOP,
            "--install-dir",
            &install_dir,
        ])
        .status()
        .expect("run installer stop helper");

    assert_eq!(helper.code(), Some(0));
    assert_eq!(
        wait_with_deadline(&mut resident, "installer helper stop").code(),
        Some(0)
    );
    assert_eq!(run_for(&["status"], &instance).status.code(), Some(1));
}

#[test]
fn installer_stop_action_accepts_an_already_stopped_daemon() {
    let instance = test_instance_id();
    let install_dir = std::env::temp_dir().display().to_string();
    let helper = Command::new(helper_binary())
        .env("WCENTER_WINDOWS_CONTROL_STATE", &instance)
        .args([
            "--action",
            wcenter::platforms::windows::installer::HELPER_STOP,
            "--install-dir",
            &install_dir,
        ])
        .status()
        .expect("run installer stop helper");

    assert_eq!(helper.code(), Some(0));
}
