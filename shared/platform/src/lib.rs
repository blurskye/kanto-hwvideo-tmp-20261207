//! Shared OS leaf facilities used by more than one binary without backend policy.
//!
//! Explicit frontend-selected file custody lives here because native clients,
//! ingress uploads and the CLI all need the same regular-file check.

#[cfg(feature = "saved-avatar")]
pub mod avatar;
pub mod clock;

#[cfg(any(target_os = "linux", target_os = "android"))]
pub mod device_records;
pub mod private_file;
pub mod request_identity;
pub mod selected_file;

#[cfg(all(unix, feature = "installation"))]
pub mod installation;
#[cfg(all(windows, feature = "installation"))]
#[path = "installation/windows.rs"]
pub mod installation;
#[cfg(feature = "installation")]
pub mod local_pipe;
pub mod native_files;
#[cfg(any(unix, windows))]
pub mod network;
#[cfg(target_os = "linux")]
pub mod newer_wins;
#[cfg(feature = "installation")]
pub mod paths;
#[cfg(target_os = "linux")]
pub mod software_gl;
