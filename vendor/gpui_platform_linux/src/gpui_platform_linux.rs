#![cfg(any(target_os = "linux", target_os = "freebsd"))]
pub(crate) mod linux;

pub use linux::{current_platform, linux_platform};
#[cfg(feature = "wayland")]
pub use linux::wayland::clipboard::set_drag_portal_key_provider;
