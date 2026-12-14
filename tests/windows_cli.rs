#![cfg(target_os = "windows")]

use std::process::Command;

fn run(arguments: &[&str]) -> std::process::Output {
    run_for(arguments, &test_instance_id())
}

fn run_for(arguments: &[&str], instance: &str) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_wcenter"))
        .env("WCENTER_WINDOWS_CONTROL_ONLY", "1")
        .env("WCENTER_WINDOWS_CONTROL_STATE", instance)
        .args(arguments)
        .output()
        .expect("run Windows wcenter command")
}

#[test]
fn duplicate_start_is_idempotent_and_prints_the_exact_result() {
    let instance = test_instance_id();
    let mut first = Command::new(env!("CARGO_BIN_EXE_wcenter"))
        .env("WCENTER_WINDOWS_CONTROL_ONLY", "1")
        .env("WCENTER_WINDOWS_CONTROL_STATE", &instance)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("spawn first control-only instance");

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while std::time::Instant::now() < deadline {
        if run_for(&["status"], &instance).status.success() {
            break;
        }
        if first.try_wait().expect("query first instance").is_some() {
            panic!("first instance exited before control became ready");
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }

    let duplicate = run_for(&[], &instance);
    assert_eq!(duplicate.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&duplicate.stdout),
        "wcenter is already running\n"
    );

    assert_eq!(run_for(&["quit"], &instance).status.code(), Some(0));
    assert_eq!(
        wait_with_deadline(&mut first, "quit after duplicate start").code(),
        Some(0)
    );
    assert_eq!(run_for(&["status"], &instance).status.code(), Some(1));
}

#[test]
fn quit_response_precedes_a_clean_process_exit_and_restart() {
    let instance = test_instance_id();
    let mut first = Command::new(env!("CARGO_BIN_EXE_wcenter"))
        .env("WCENTER_WINDOWS_CONTROL_ONLY", "1")
        .env("WCENTER_WINDOWS_CONTROL_STATE", &instance)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("spawn control-only wcenter");

    wait_until_control_ready(&mut first, &instance);
    assert_eq!(run_for(&["quit"], &instance).status.code(), Some(0));
    assert_eq!(
        wait_with_deadline(&mut first, "accepted quit").code(),
        Some(0)
    );

    let mut restarted = Command::new(env!("CARGO_BIN_EXE_wcenter"))
        .env("WCENTER_WINDOWS_CONTROL_ONLY", "1")
        .env("WCENTER_WINDOWS_CONTROL_STATE", &instance)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("restart control-only wcenter");
    wait_until_control_ready(&mut restarted, &instance);
    assert_eq!(run_for(&["quit"], &instance).status.code(), Some(0));
    assert_eq!(
        wait_with_deadline(&mut restarted, "restarted quit").code(),
        Some(0)
    );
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

fn wait_until_control_ready(child: &mut std::process::Child, instance: &str) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while std::time::Instant::now() < deadline {
        if run_for(&["status"], instance).status.success() {
            return;
        }
        assert!(
            child.try_wait().expect("query resident").is_none(),
            "resident exited before control became ready"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    panic!("control channel did not become ready");
}

#[test]
fn status_without_a_resident_runtime_exits_one_without_fake_status_output() {
    let output = run(&["status"]);

    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("cannot access running wcenter daemon"),
        "stderr must explain that the daemon is unavailable: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn pause_resume_and_quit_without_an_instance_exit_one() {
    for arguments in [
        vec!["pause"],
        vec!["resume"],
        vec!["quit"],
        vec!["autostart", "on"],
        vec!["autostart", "off"],
        vec!["autostart", "status"],
    ] {
        let command = arguments.join(" ");
        let output = run(&arguments);
        assert_eq!(output.status.code(), Some(1), "{command}");
        assert!(output.stdout.is_empty(), "{command}");
        assert!(
            String::from_utf8_lossy(&output.stderr)
                .contains("cannot access running wcenter daemon"),
            "{command}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[test]
fn version_output_is_available_without_starting_the_daemon() {
    let output = run(&["--version"]);
    assert!(output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        format!("wcenter {}\n", env!("CARGO_PKG_VERSION"))
    );
    assert!(output.stderr.is_empty());
}

#[test]
fn help_output_is_available_without_starting_the_daemon() {
    for argument in ["--help", "-h"] {
        let output = run(&[argument]);
        assert!(output.status.success(), "{argument}");
        assert_eq!(
            String::from_utf8_lossy(&output.stdout),
            format!("{}\n", wcenter::cli::USAGE)
        );
        assert!(output.stderr.is_empty(), "{argument}");
    }
}

#[test]
fn invalid_arguments_print_usage_and_exit_with_code_two() {
    let output = run(&["center"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        format!("{}\n", wcenter::cli::USAGE)
    );
}

fn wait_with_deadline(child: &mut std::process::Child, label: &str) -> std::process::ExitStatus {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        if let Some(status) = child.try_wait().expect("query child") {
            return status;
        }
        assert!(std::time::Instant::now() < deadline, "{label} timed out");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}
