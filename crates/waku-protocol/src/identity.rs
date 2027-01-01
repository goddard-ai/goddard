//! Shared application identity used by the daemon and desktop client.

#[cfg(debug_assertions)]
pub const APP_NAME: &str = "Goddard Debug";
#[cfg(not(debug_assertions))]
pub const APP_NAME: &str = "Goddard";

#[cfg(debug_assertions)]
pub const APP_ID: &str = "org.goddardai.app.debug";
#[cfg(not(debug_assertions))]
pub const APP_ID: &str = "org.goddardai.app";

#[cfg(debug_assertions)]
pub const DATA_DIRECTORY_NAME: &str = "Goddard Debug";
#[cfg(not(debug_assertions))]
pub const DATA_DIRECTORY_NAME: &str = "Goddard";

/// Local debug builds use the checkout. A packaged debug app and daemon
/// run on another machine, where the build runner's drive may not exist.
pub fn default_data_directory() -> std::path::PathBuf {
    if cfg!(debug_assertions) && option_env!("GODDARD_PORTABLE_DEBUG").is_none() {
        let manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        return manifest.ancestors().nth(2).unwrap_or(manifest).join("temp");
    }
    dirs::data_local_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join(DATA_DIRECTORY_NAME)
}

/// Per-user configuration directory beneath the home directory. The daemon
/// and release desktop both anchor settings and projectless workspaces here.
pub const HOME_DIRECTORY_NAME: &str = ".goddard";

/// Identity carried by pre-Goddard builds. Startup migration copies each of
/// these directories to its current name once, then leaves the source alone.
#[cfg(debug_assertions)]
pub const LEGACY_DATA_DIRECTORY_NAME: &str = "Waku Debug";
#[cfg(not(debug_assertions))]
pub const LEGACY_DATA_DIRECTORY_NAME: &str = "Waku";

pub const LEGACY_HOME_DIRECTORY_NAME: &str = ".waku";
