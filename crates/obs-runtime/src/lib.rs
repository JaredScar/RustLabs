//! The only crate allowed to call libobs.
//!
//! [`ObsRuntime`] owns one thread. Everything else sends it a request and waits.
//! High-frequency data (audio meters, stats) must be throttled before it leaves this crate.

#![cfg_attr(not(any(windows, target_os = "linux")), allow(unused))]

#[cfg(not(any(windows, target_os = "linux")))]
compile_error!("RustLabs supports Windows and Linux. macOS is not wired up yet.");

mod delay_filter;
mod error;
mod logger;
mod paths;
mod platform;
mod runtime;
mod session;
mod types;

pub use error::RuntimeError;
pub use paths::{data_dir, videos_dir};
pub use runtime::{capture_titles, ObsRuntime};
pub use types::{
    AppliedFilter, AudioChannel, AudioLevel, CapabilitiesSnapshot, EncoderInfo, FieldOption,
    FilterChoice, GameWindow, PreviewFrame, RecordingInfo, RuntimeConfig, SourceField,
    SourceInspector, SourceTransform, StreamSettings, StudioHealth, StudioSnapshot, StudioSource,
    VideoEncoderChoice,
};
