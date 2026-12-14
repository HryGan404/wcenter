#![cfg(target_os = "windows")]

use std::process::Command;

#[test]
fn status_without_a_resident_runtime_exits_one_without_fake_status_output() {
    let output = Command::new(env!("CARGO_BIN_EXE_wcenter"))
        .arg("status")
        .output()
        .expect("run Windows status command");

    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("cannot access running wcenter daemon"),
        "stderr must explain that the daemon is unavailable: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}
