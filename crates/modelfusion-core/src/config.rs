use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
};

use crate::{ApiKeyConfig, ApiKeyRegistry, FusionConfig, ModelFusionError, Result};

pub fn load_config(path: impl AsRef<Path>) -> Result<FusionConfig> {
    let path = path.as_ref();
    let content = fs::read_to_string(path)?;
    let mut config: FusionConfig = toml::from_str(&content)?;
    let base_dir = path.parent();
    resolve_provider_paths(&mut config, base_dir);
    apply_key_registry(&mut config, base_dir)?;
    Ok(config)
}

fn apply_key_registry(config: &mut FusionConfig, base_dir: Option<&Path>) -> Result<()> {
    let Some(keys_file) = config.secrets.keys_file.as_deref() else {
        return Ok(());
    };
    let keys_file = resolve_relative_path(keys_file, base_dir);
    let content = fs::read_to_string(&keys_file)?;
    let mut registry: ApiKeyRegistry = toml::from_str(&content)?;
    resolve_key_paths(&mut registry, keys_file.parent());

    let keys_by_id = registry
        .keys
        .into_iter()
        .map(|key| (key.id.clone(), key))
        .collect::<HashMap<_, _>>();

    for provider in &mut config.providers {
        let Some(api_key_ref) = provider.api_key_ref.as_deref() else {
            continue;
        };
        let key = keys_by_id.get(api_key_ref).ok_or_else(|| {
            ModelFusionError::InvalidConfig(format!(
                "provider `{}` references unknown api key `{api_key_ref}`",
                provider.id
            ))
        })?;

        merge_key(provider, key);
    }

    Ok(())
}

fn merge_key(provider: &mut crate::ProviderConfig, key: &ApiKeyConfig) {
    if provider.api_key.is_none() {
        provider.api_key = key.api_key.clone();
    }
    if provider.api_key_file.is_none() {
        provider.api_key_file = key.api_key_file.clone();
    }
    if provider.api_key_env.is_none() {
        provider.api_key_env = key.api_key_env.clone();
    }
}

fn resolve_key_paths(registry: &mut ApiKeyRegistry, base_dir: Option<&Path>) {
    let Some(base_dir) = base_dir else {
        return;
    };

    for key in &mut registry.keys {
        if let Some(path) = key.api_key_file.as_deref() {
            let key_path = Path::new(path);
            if key_path.is_relative() {
                key.api_key_file = Some(path_to_string(base_dir.join(key_path)));
            }
        }
    }
}

fn resolve_provider_paths(config: &mut FusionConfig, base_dir: Option<&Path>) {
    let Some(base_dir) = base_dir else {
        return;
    };

    for provider in &mut config.providers {
        if let Some(path) = provider.api_key_file.as_deref() {
            let key_path = Path::new(path);
            if key_path.is_relative() {
                provider.api_key_file = Some(path_to_string(base_dir.join(key_path)));
            }
        }
    }
}

fn resolve_relative_path(path: &str, base_dir: Option<&Path>) -> PathBuf {
    let path = Path::new(path);
    if path.is_absolute() {
        return path.to_path_buf();
    }

    match base_dir {
        Some(base_dir) => base_dir.join(path),
        None => path.to_path_buf(),
    }
}

fn path_to_string(path: PathBuf) -> String {
    path.to_string_lossy().into_owned()
}

#[cfg(test)]
mod tests {
    use std::{
        fs,
        time::{SystemTime, UNIX_EPOCH},
    };

    use super::*;

    #[test]
    fn loads_api_key_registry_and_resolves_relative_paths() {
        let root = std::env::temp_dir().join(format!(
            "modelfusion-config-test-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(root.join("keys")).unwrap();
        fs::write(root.join("keys").join("openai.key"), "test-key").unwrap();
        fs::write(
            root.join("keys.toml"),
            r#"
            [[keys]]
            id = "openai-primary"
            provider = "openai"
            file = "keys/openai.key"
            "#,
        )
        .unwrap();
        fs::write(
            root.join("models.toml"),
            r#"
            [secrets]
            keys_file = "keys.toml"

            [[providers]]
            id = "openai-fast"
            kind = "openai-compatible"
            base_url = "https://api.openai.com/v1"
            model = "gpt-4o-mini"
            api_key_ref = "openai-primary"

            [[agents]]
            id = "worker"
            provider = "openai-fast"
            "#,
        )
        .unwrap();

        let config = load_config(root.join("models.toml")).unwrap();
        let provider = &config.providers[0];
        assert_eq!(provider.api_key_ref.as_deref(), Some("openai-primary"));
        assert!(
            provider
                .api_key_file
                .as_deref()
                .unwrap()
                .ends_with("keys\\openai.key")
                || provider
                    .api_key_file
                    .as_deref()
                    .unwrap()
                    .ends_with("keys/openai.key")
        );
    }
}
