use crate::adapters::registry_file;
use crate::domain::registry::Registry;
use std::path::Path;

pub fn default_path() -> Result<std::path::PathBuf, String> {
    if cfg!(windows) {
        let app_data = std::env::var_os("APPDATA")
            .ok_or_else(|| "APPDATA is not set; pass --path explicitly".to_owned())?;
        return Ok(std::path::PathBuf::from(app_data)
            .join("igris")
            .join("registry.toml"));
    }
    if let Some(config_home) = std::env::var_os("XDG_CONFIG_HOME") {
        return Ok(std::path::PathBuf::from(config_home)
            .join("igris")
            .join("registry.toml"));
    }
    let home = std::env::var_os("HOME")
        .ok_or_else(|| "HOME is not set; pass --path explicitly".to_owned())?;
    Ok(std::path::PathBuf::from(home)
        .join(".config")
        .join("igris")
        .join("registry.toml"))
}

pub fn load(path: &Path) -> Result<Registry, String> {
    let contents = registry_file::read(path)?;
    let registry: Registry = toml::from_str(&contents)
        .map_err(|error| format!("invalid registry {}: {error}", path.display()))?;
    registry.validate()?;
    Ok(registry)
}

/// Loads the registry, or returns `None` when the file does not exist.
pub fn load_if_exists(path: &Path) -> Result<Option<Registry>, String> {
    if !path.exists() {
        return Ok(None);
    }
    load(path).map(Some)
}

pub fn init_template() -> String {
    let machine_id = std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .unwrap_or_else(|_| "this-machine".to_owned())
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || matches!(character, '-' | '_') {
                character
            } else {
                '_'
            }
        })
        .collect::<String>();
    let machine_id = if machine_id.is_empty() {
        "this-machine".to_owned()
    } else {
        machine_id
    };
    let os = if cfg!(windows) {
        "windows"
    } else if cfg!(target_os = "macos") {
        "macos"
    } else {
        "linux"
    };
    format!(
        r#"schema_version = 1

[machine]
id = "{machine_id}"
os = "{os}"

[control_plane]
remote = "https://github.com/DoniLite/igris.git"
revision = "main"

[models.defaults]
# Map harness ids to model profile ids, for example:
# codex = "ollama_local"

# Long memory (session records). Point it at a private folder you can
# synchronize, for example your workbench:
# [memory]
# path = "C:/Projects/.workspace/memory"

# [model_profiles.ollama_local]
# provider = "ollama"
# model = "qwen3.5"
# endpoint = "http://127.0.0.1:11434"
# credential_ref = "none"
"#
    )
}

pub fn create(path: &Path) -> Result<(), String> {
    registry_file::write_new(path, &init_template())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_registry_is_not_an_error() {
        let path =
            std::env::temp_dir().join(format!("igris-no-registry-{}.toml", std::process::id()));
        assert!(load_if_exists(&path).expect("no error").is_none());
    }

    #[test]
    fn an_existing_registry_is_loaded() {
        let path = std::env::temp_dir().join(format!("igris-registry-{}.toml", std::process::id()));
        std::fs::write(&path, init_template()).expect("write registry");
        let loaded = load_if_exists(&path);
        let _ = std::fs::remove_file(&path);
        assert!(loaded.expect("valid").is_some());
    }

    #[test]
    fn a_malformed_registry_is_still_an_error() {
        let path =
            std::env::temp_dir().join(format!("igris-bad-registry-{}.toml", std::process::id()));
        std::fs::write(&path, "schema_version = 99\n").expect("write registry");
        let loaded = load_if_exists(&path);
        let _ = std::fs::remove_file(&path);
        assert!(loaded.is_err());
    }
}
