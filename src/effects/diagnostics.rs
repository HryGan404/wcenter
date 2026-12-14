use std::sync::Arc;
use std::time::SystemTime;

use crate::application::TriggerOutcome;

pub type DiagnosticSink = Arc<dyn Fn(&str) + Send + Sync>;
pub type Clock = Arc<dyn Fn() -> String + Send + Sync>;
pub type TimeSource = Arc<dyn Fn() -> SystemTime + Send + Sync>;
pub type LocalTimeFormatter = Arc<dyn Fn(SystemTime) -> String + Send + Sync>;

pub trait Diagnostics {
    fn diagnostic(&self, _message: &str) {}
    fn started(&self);
    fn stopped(&self);
    fn paused(&self);
    fn resumed(&self);
    fn trigger_registered(&self);
    fn trigger_registration_failed(&self, error: &str);
    fn trigger_succeeded(&self, outcome: TriggerOutcome);
    fn trigger_skipped(&self, window: Option<u32>, reason: &str);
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
    fn trigger_skipped(&self, _window: Option<u32>, _reason: &str) {}
    fn window_system_error(&self, _error: &str) {}
    fn control_error(&self, _error: &str) {}
    fn tray_error(&self, _error: &str) {}
    fn autostart_error(&self, _error: &str) {}
}
