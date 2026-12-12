//! Google Play client: a Rust port of the parts of Aurora OSS gplayapi that
//! Yamako needs (login, details, bulk details, delivery, download).

pub mod api;
pub mod device;
pub mod session;

#[allow(clippy::all, non_snake_case, dead_code)]
pub mod proto {
    include!(concat!(env!("OUT_DIR"), "/_.rs"));
}

pub use api::{download, download_cancellable, AppInfo, Cancelled, Delivery, DeliveryFile, FileKind, Play, PlayError};
pub use device::Device;
pub use session::Session;
