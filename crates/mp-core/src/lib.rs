//! Platform-independent core of Yamako: settings, library, update logic.
//! Nothing in here touches Android, so it builds and tests on the host.

pub mod library;
pub mod settings;
pub mod store;
pub mod updates;
pub mod version;

/// Yamako's own GitHub repo, used for self-update.
pub const SELF_REPO: &str = "xacnio/yamako";

/// Default anonymous Play account dispenser (Aurora Store's public one).
/// Editable in settings.
pub const DEFAULT_DISPENSER_URL: &str = "https://auroraoss.com/api/auth";

pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
