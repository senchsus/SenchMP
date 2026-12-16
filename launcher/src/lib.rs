//! Sench MP launcher services for VODKA.

pub use larp::is_running as game_running;
pub mod config;
pub mod host;
pub mod join;
pub mod larp;
pub mod saves;
pub mod servers;
pub mod sessions;
pub mod split;
pub mod theme;
pub mod update;

/// The launcher's own version (separate from the mod's `0.<milestone>.<n>`).
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// The folder the launcher's exe is in: a release zip has `mods\`, `server\` and `presets\` beside it.
pub fn exe_dir() -> std::path::PathBuf {
    std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.to_path_buf())).unwrap_or_else(|| std::path::PathBuf::from("."))
}

/// `%USERPROFILE%` (Windows) or `$HOME`.
pub fn home_dir() -> Option<std::path::PathBuf> {
    std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")).map(Into::into)
}
