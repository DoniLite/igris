pub mod adapters;
pub mod application;
pub mod cli;
pub mod domain;
pub mod protocols;

use std::path::PathBuf;

pub fn registry_path() -> Result<PathBuf, String> {
    if cfg!(windows) {
        let app_data = std::env::var_os("APPDATA")
            .ok_or_else(|| "APPDATA is not set; pass --path explicitly".to_owned())?;
        return Ok(PathBuf::from(app_data).join("igris").join("registry.toml"));
    }

    if let Some(config_home) = std::env::var_os("XDG_CONFIG_HOME") {
        return Ok(PathBuf::from(config_home)
            .join("igris")
            .join("registry.toml"));
    }

    let home = std::env::var_os("HOME")
        .ok_or_else(|| "HOME is not set; pass --path explicitly".to_owned())?;
    Ok(PathBuf::from(home)
        .join(".config")
        .join("igris")
        .join("registry.toml"))
}
