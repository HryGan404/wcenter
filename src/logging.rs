//! Startup diagnostics. Full rotation and the complete LOG-01/02 contract
//! belong to #6.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::Arc;

pub type DiagnosticSink = Arc<dyn Fn(&str) + Send + Sync>;

pub fn log_path() -> PathBuf {
    let state = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/state")))
        .unwrap_or_else(|| PathBuf::from(".local/state"));
    state.join("wcenter/wcenter.log")
}

/// Writes diagnostics to stderr and, best effort, the user log. A broken log
/// must never block X11 startup or centering.
pub fn diagnostic(message: &str) {
    eprintln!("{message}");
    let path = log_path();
    let Some(parent) = path.parent() else {
        return;
    };
    if fs::create_dir_all(parent).is_err() {
        return;
    }
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(file, "{message}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn log_path_is_under_the_xdg_state_directory() {
        let old = std::env::var_os("XDG_STATE_HOME");
        // SAFETY: this test is the only test that mutates this process variable.
        unsafe { std::env::set_var("XDG_STATE_HOME", "/tmp/wcenter-state-test") };
        assert_eq!(
            log_path(),
            PathBuf::from("/tmp/wcenter-state-test/wcenter/wcenter.log")
        );
        match old {
            Some(value) => unsafe { std::env::set_var("XDG_STATE_HOME", value) },
            None => unsafe { std::env::remove_var("XDG_STATE_HOME") },
        }
    }
}
