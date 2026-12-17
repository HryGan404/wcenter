use std::sync::Arc;
use std::time::SystemTime;

use crate::application::TriggerOutcome;

pub type DiagnosticSink = Arc<dyn Fn(&str) + Send + Sync>;
pub type Clock = Arc<dyn Fn() -> String + Send + Sync>;
pub type TimeSource = Arc<dyn Fn() -> SystemTime + Send + Sync>;
pub type LocalTimeFormatter = Arc<dyn Fn(SystemTime) -> String + Send + Sync>;

/// Recognize numbered rotation files beyond .1. Limit the index to one byte
/// so date-stamped copies (e.g. wcenter.log.20261216) remain user-owned.
pub(crate) fn is_extra_log_archive(current: &str, name: &str) -> bool {
    name.strip_prefix(current)
        .and_then(|suffix| suffix.strip_prefix('.'))
        .is_some_and(|index| {
            !index.starts_with('0')
                && index.bytes().all(|byte| byte.is_ascii_digit())
                && index.parse::<u8>().is_ok_and(|number| number > 1)
        })
}

pub trait Diagnostics {
    fn diagnostic(&self, _message: &str) {}
    fn started(&self);
    fn stopped(&self);
    fn paused(&self);
    fn resumed(&self);
    fn trigger_registered(&self);
    fn trigger_registration_failed(&self, error: &str);
    fn trigger_succeeded(&self, outcome: TriggerOutcome);
    fn trigger_skipped(&self, window: Option<usize>, reason: &str);
    fn window_system_warning(&self, _message: &str) {}
    fn window_system_error(&self, error: &str);
    fn control_error(&self, error: &str);
    fn tray_error(&self, error: &str);
    fn autostart_error(&self, error: &str);
}

pub struct NoopDiagnostics;

impl Diagnostics for NoopDiagnostics {
    fn started(&self) {}
    fn stopped(&self) {}
    fn paused(&self) {}
    fn resumed(&self) {}
    fn trigger_registered(&self) {}
    fn trigger_registration_failed(&self, _error: &str) {}
    fn trigger_succeeded(&self, _outcome: TriggerOutcome) {}
    fn trigger_skipped(&self, _window: Option<usize>, _reason: &str) {}
    fn window_system_error(&self, _error: &str) {}
    fn control_error(&self, _error: &str) {}
    fn tray_error(&self, _error: &str) {}
    fn autostart_error(&self, _error: &str) {}
}
