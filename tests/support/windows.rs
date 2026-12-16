use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

pub fn command_for(instance: &str) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_wcenter"));
    command
        .stdin(Stdio::null())
        .env("WCENTER_WINDOWS_CONTROL_STATE", instance);
    command
}

pub fn run_for(arguments: &[&str], instance: &str) -> std::process::Output {
    command_for(instance)
        .args(arguments)
        .output()
        .expect("run Windows wcenter command")
}

pub fn spawn_resident(instance: &str) -> Child {
    command_for(instance)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn control-only wcenter")
}

pub fn wait_until_control_ready(child: &mut Child, instance: &str) {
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

pub fn wait_with_deadline(child: &mut Child, context: &str) -> std::process::ExitStatus {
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

pub fn test_instance_id() -> String {
    format!(
        "{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos()
    )
}
