#![cfg(target_os = "windows")]

use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

fn command_for(instance: &str) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_wcenter"));
    command
        .env("WCENTER_WINDOWS_CONTROL_ONLY", "1")
        .env("WCENTER_WINDOWS_CONTROL_STATE", instance);
    command
}

fn run_for(arguments: &[&str], instance: &str) -> std::process::Output {
    command_for(instance)
        .args(arguments)
        .output()
        .expect("run Windows wcenter command")
}

fn spawn_resident(instance: &str) -> Child {
    command_for(instance)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn control-only wcenter")
}

fn spawn_production_resident() -> Child {
    Command::new(env!("CARGO_BIN_EXE_wcenter"))
        .env("WCENTER_WINDOWS_CONTROL_ONLY", "1")
        .env_remove("WCENTER_WINDOWS_CONTROL_STATE")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn production-named control-only wcenter")
}

fn wait_until_control_ready(child: &mut Child, instance: &str) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if run_for(&["status"], instance).status.success() {
            return;
        }
        assert!(
            child.try_wait().expect("query resident").is_none(),
            "resident exited before control became ready"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("control channel did not become ready");
}

fn helper_binary() -> std::path::PathBuf {
    std::path::PathBuf::from(env!("CARGO_BIN_EXE_wcenter-installer"))
}

fn wait_with_deadline(child: &mut Child, context: &str) -> std::process::ExitStatus {
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if let Some(status) = child.try_wait().expect("query child") {
            return status;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let _ = child.kill();
    let status = child.wait().expect("reap timed-out child");
    panic!("{context} did not complete before the deadline: {status}");
}

fn wait_until_production_control_ready(child: &mut Child) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        let status = Command::new(env!("CARGO_BIN_EXE_wcenter"))
            .env("WCENTER_WINDOWS_CONTROL_ONLY", "1")
            .env_remove("WCENTER_WINDOWS_CONTROL_STATE")
            .arg("status")
            .output()
            .expect("status production resident");
        if status.status.success() {
            return;
        }
        assert!(
            child.try_wait().expect("query resident").is_none(),
            "resident exited before control became ready"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("control channel did not become ready");
}

fn test_instance_id() -> String {
    format!(
        "{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos()
    )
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

#[test]
fn installer_helper_detects_and_stops_the_production_suffixed_resident() {
    let mut resident = spawn_production_resident();
    wait_until_production_control_ready(&mut resident);

    let install_dir = std::env::temp_dir().display().to_string();
    let helper = Command::new(helper_binary())
        .env_remove("WCENTER_WINDOWS_CONTROL_STATE")
        .args([
            "--action",
            wcenter::platforms::windows::installer::HELPER_STOP,
            "--install-dir",
            &install_dir,
        ])
        .status()
        .expect("run installer stop helper without test suffix");

    assert_eq!(helper.code(), Some(0));
    assert_eq!(
        wait_with_deadline(&mut resident, "installer helper production stop").code(),
        Some(0)
    );
}
