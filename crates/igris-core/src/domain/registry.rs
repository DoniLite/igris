use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};

pub const SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Registry {
    pub schema_version: u32,
    pub machine: Machine,
    pub control_plane: ControlPlane,
    #[serde(default)]
    pub projects: Vec<Project>,
    #[serde(default)]
    pub tools: Vec<Tool>,
    #[serde(default)]
    pub model_profiles: BTreeMap<String, ModelProfile>,
    #[serde(default)]
    pub models: ModelDefaults,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Machine {
    pub id: String,
    pub os: String,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ControlPlane {
    pub remote: String,
    pub revision: String,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Project {
    pub id: String,
    pub organization: String,
    pub remote: String,
    pub revision: String,
    pub path: String,
    #[serde(default)]
    pub active: bool,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Tool {
    pub id: String,
    pub repository: String,
    pub revision: String,
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub platforms: Vec<String>,
}

#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ModelDefaults {
    #[serde(default)]
    pub defaults: BTreeMap<String, String>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ModelProfile {
    pub provider: String,
    pub model: String,
    #[serde(default)]
    pub endpoint: Option<String>,
    #[serde(default = "default_credential_ref")]
    pub credential_ref: String,
}

fn default_credential_ref() -> String {
    "none".to_owned()
}

impl Registry {
    pub fn validate(&self) -> Result<(), String> {
        if self.schema_version != SCHEMA_VERSION {
            return Err(format!(
                "unsupported registry schema {}; this build supports {}",
                self.schema_version, SCHEMA_VERSION
            ));
        }
        require_text("machine.id", &self.machine.id)?;
        require_text("machine.os", &self.machine.os)?;
        require_text("control_plane.remote", &self.control_plane.remote)?;
        require_text("control_plane.revision", &self.control_plane.revision)?;

        let mut project_ids = HashSet::new();
        for project in &self.projects {
            require_text("project.id", &project.id)?;
            require_text("project.organization", &project.organization)?;
            require_text("project.remote", &project.remote)?;
            require_text("project.revision", &project.revision)?;
            require_text("project.path", &project.path)?;
            if !project_ids.insert(&project.id) {
                return Err(format!("duplicate project id: {}", project.id));
            }
        }

        let mut tool_ids = HashSet::new();
        for tool in &self.tools {
            require_text("tool.id", &tool.id)?;
            require_text("tool.repository", &tool.repository)?;
            require_text("tool.revision", &tool.revision)?;
            if !tool_ids.insert(&tool.id) {
                return Err(format!("duplicate tool id: {}", tool.id));
            }
        }

        for (profile_id, profile) in &self.model_profiles {
            require_text("model profile id", profile_id)?;
            require_text("model profile provider", &profile.provider)?;
            require_text("model profile model", &profile.model)?;
            validate_credential_ref(&profile.credential_ref)?;
            if let Some(endpoint) = &profile.endpoint {
                validate_endpoint(endpoint)?;
            }
        }

        for (harness, profile_id) in &self.models.defaults {
            require_text("model default harness", harness)?;
            if !self.model_profiles.contains_key(profile_id) {
                return Err(format!(
                    "model default for {harness} references missing profile {profile_id}"
                ));
            }
        }
        Ok(())
    }
}

fn require_text(name: &str, value: &str) -> Result<(), String> {
    if value.trim().is_empty() {
        return Err(format!("{name} must not be empty"));
    }
    Ok(())
}

fn validate_endpoint(endpoint: &str) -> Result<(), String> {
    let Some((scheme, remainder)) = endpoint.split_once("://") else {
        return Err("model endpoint must use an http:// or https:// URL".to_owned());
    };
    if !matches!(scheme, "http" | "https") || remainder.is_empty() {
        return Err("model endpoint must use an http:// or https:// URL".to_owned());
    }
    let authority = remainder.split('/').next().unwrap_or_default();
    if authority.is_empty()
        || authority.contains('@')
        || endpoint.contains('?')
        || endpoint.contains('#')
    {
        return Err("model endpoint must not embed credentials".to_owned());
    }
    Ok(())
}

fn validate_credential_ref(value: &str) -> Result<(), String> {
    if value == "none" {
        return Ok(());
    }
    if let Some(name) = value.strip_prefix("env:") {
        if !name.is_empty()
            && name.chars().all(|character| {
                character.is_ascii_uppercase() || character.is_ascii_digit() || character == '_'
            })
        {
            return Ok(());
        }
    }
    if let Some(reference) = value.strip_prefix("keyring:") {
        if reference
            .split_once('/')
            .is_some_and(|(service, account)| !service.is_empty() && !account.is_empty())
        {
            return Ok(());
        }
    }
    Err("credential_ref must be 'none', 'env:VARIABLE', or 'keyring:SERVICE/ACCOUNT'".to_owned())
}
