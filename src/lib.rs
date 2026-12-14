pub mod application;
pub mod cli;
pub mod effects;
pub mod platform;
pub mod system;
#[cfg(any(target_os = "windows", test))]
pub mod windows;

#[cfg(target_os = "linux")]
pub mod autostart;
#[cfg(target_os = "linux")]
pub mod control;
#[cfg(target_os = "linux")]
pub mod daemon;
#[cfg(target_os = "linux")]
pub mod logging;
#[cfg(target_os = "linux")]
pub mod tray;
#[cfg(target_os = "linux")]
pub mod x11;

pub use application::{
    ApplicationService, Request, Response, RunState, TRIGGER_LABEL, TriggerOutcome,
};
