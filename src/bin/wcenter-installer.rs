#[cfg(windows)]
fn main() -> std::process::ExitCode {
    std::process::ExitCode::from(
        wcenter::platforms::windows::installer::helper_main_with_args(std::env::args()) as u8,
    )
}

#[cfg(not(windows))]
fn main() {
    eprintln!("wcenter-installer is only available on Windows");
    std::process::exit(1601);
}
