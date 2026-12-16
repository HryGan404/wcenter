#![cfg(all(
    target_os = "windows",
    feature = "windows-test-runtime",
    debug_assertions
))]

#[path = "support/windows.rs"]
mod support;
use support::*;

fn run(arguments: &[&str]) -> std::process::Output {
    run_for(arguments, &test_instance_id())
}

#[test]
fn duplicate_start_is_idempotent_and_prints_the_exact_result() {
    let instance = test_instance_id();
    let mut first = spawn_resident(&instance);
    wait_until_control_ready(&mut first, &instance);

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
    let mut first = spawn_resident(&instance);

    wait_until_control_ready(&mut first, &instance);
    assert_eq!(run_for(&["quit"], &instance).status.code(), Some(0));
    assert_eq!(
        wait_with_deadline(&mut first, "accepted quit").code(),
        Some(0)
    );

    let mut restarted = spawn_resident(&instance);
    wait_until_control_ready(&mut restarted, &instance);
    assert_eq!(run_for(&["quit"], &instance).status.code(), Some(0));
    assert_eq!(
        wait_with_deadline(&mut restarted, "restarted quit").code(),
        Some(0)
    );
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
