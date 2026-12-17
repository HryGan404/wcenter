//! Native Platform implementations selected by the process entry point.

#[cfg(target_os = "linux")]
pub mod linux;
#[cfg(any(target_os = "windows", test))]
pub mod windows;

#[cfg(target_os = "linux")]
pub use linux as native;
#[cfg(target_os = "windows")]
pub use windows as native;
