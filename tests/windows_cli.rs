#![cfg(target_os = "windows")]

use std::process::Command;

fn run(arguments: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_wcenter"))
        .args(arguments)
        .output()
        .expect("run Windows wcenter command")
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
    for command in ["pause", "resume", "quit"] {
        let output = run(&[command]);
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
fn duplicate_start_is_idempotent_and_prints_the_exact_result() {
    let mut first = Command::new(env!("CARGO_BIN_EXE_wcenter"))
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("spawn the first wcenter instance");

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while std::time::Instant::now() < deadline {
        if run(&["status"]).status.success() {
            break;
        }
        if first.try_wait().expect("query first instance").is_some() {
            panic!("first wcenter instance exited before its control pipe was ready");
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }

    let duplicate = run(&[]);
    assert_eq!(duplicate.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&duplicate.stdout),
        "wcenter is already running\n"
    );

    let quit = run(&["quit"]);
    assert_eq!(quit.status.code(), Some(0));
    assert!(run(&["pause"]).status.code() == Some(1));
    assert!(run(&["resume"]).status.code() == Some(1));
    let status = wait_with_deadline(&mut first, "first accepted quit");
    assert_eq!(status.code(), Some(0));
    assert!(
        run(&["status"]).status.code() == Some(1),
        "status must fail after Quit releases the control channel"
    );
}

#[test]
fn quit_does_not_depend_on_reacquiring_the_global_hotkey_after_a_pause() {
    let mut first = Command::new(env!("CARGO_BIN_EXE_wcenter"))
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("spawn wcenter");

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while std::time::Instant::now() < deadline && !run(&["status"]).status.success() {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert_eq!(run(&["quit"]).status.code(), Some(0));
    assert_eq!(
        wait_with_deadline(&mut first, "configured quit").code(),
        Some(0)
    );

    let mut restarted = Command::new(env!("CARGO_BIN_EXE_wcenter"))
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("restart wcenter");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let mut ready = false;
    while std::time::Instant::now() < deadline {
        if run(&["status"]).status.success() {
            ready = true;
            break;
        }
        assert!(
            restarted
                .try_wait()
                .expect("query restarted instance")
                .is_none(),
            "restart failed before its control pipe became ready"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert!(ready, "restarted control pipe did not become ready");
    assert_eq!(run(&["quit"]).status.code(), Some(0));
    assert_eq!(
        wait_with_deadline(&mut restarted, "restarted quit").code(),
        Some(0)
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
