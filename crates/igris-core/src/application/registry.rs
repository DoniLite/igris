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
