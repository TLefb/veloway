pub mod commands;
pub mod media;
pub mod server;
pub mod video;

use std::path::PathBuf;

pub fn default_data_dir() -> PathBuf {
    if let Some(base) = dirs::data_local_dir() {
        #[cfg(target_os = "windows")]
        {
            return base.join("Veloway");
        }
        #[cfg(not(target_os = "windows"))]
        {
            return base.join("veloway");
        }
    }
    PathBuf::from(".veloway")
}

pub fn resolve_data_dir(custom: Option<PathBuf>) -> PathBuf {
    custom.unwrap_or_else(default_data_dir)
}
