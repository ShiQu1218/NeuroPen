use once_cell::sync::Lazy;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use super::neuropen_dir;
use crate::llm::LlmProvider;

const KEYRING_SERVICE: &str = "neuropen";
/// Shared entry used before keys were stored per provider; only read for migration.
const KEYRING_LEGACY_LLM_USER: &str = "llm-api-key";
const KEYRING_STT_USER: &str = "stt-api-key";

/// LLM keys by credential store user name.
static API_KEY_CACHE: Lazy<Mutex<HashMap<String, String>>> =
    Lazy::new(|| Mutex::new(HashMap::new()));
static STT_API_KEY_CACHE: Mutex<Option<String>> = Mutex::new(None);

fn api_key_file_path() -> Result<PathBuf, String> {
    Ok(neuropen_dir()?.join("api_key"))
}

fn stt_api_key_file_path() -> Result<PathBuf, String> {
    Ok(neuropen_dir()?.join("stt_api_key"))
}

fn keyring_set(user: &str, key: &str) -> Result<(), String> {
    let entry = keyring::Entry::new(KEYRING_SERVICE, user)
        .map_err(|e| format!("Credential store error: {e}"))?;
    entry
        .set_password(key)
        .map_err(|e| format!("Failed to save key to credential store: {e}"))
}

fn keyring_read(user: &str) -> Result<Option<String>, String> {
    let entry = keyring::Entry::new(KEYRING_SERVICE, user)
        .map_err(|error| format!("Credential store error: {error}"))?;
    match entry.get_password() {
        Ok(key) => {
            let key = key.trim().to_string();
            Ok((!key.is_empty()).then_some(key))
        }
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(error) => Err(format!("Failed to read key from credential store: {error}")),
    }
}

fn keyring_get(user: &str) -> Option<String> {
    keyring_read(user).ok().flatten()
}

fn keyring_delete(user: &str) -> Result<(), String> {
    let entry = keyring::Entry::new(KEYRING_SERVICE, user)
        .map_err(|error| format!("Credential store error: {error}"))?;
    match entry.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(error) => Err(format!(
            "Failed to clear key from credential store: {error}"
        )),
    }
}

fn remove_key_file(path: &Path) -> Result<(), String> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(format!("Failed to remove legacy API key file: {error}")),
    }
}

fn restore_keyring_value(user: &str, previous_key: Option<&str>) -> Result<(), String> {
    match previous_key {
        Some(key) => keyring_set(user, key),
        None => keyring_delete(user),
    }
}

fn persist_key_and_remove_legacy(
    user: &str,
    legacy_path: &Path,
    key: Option<&str>,
) -> Result<(), String> {
    let previous_key = keyring_read(user)?;

    match key {
        Some(key) => keyring_set(user, key)?,
        None => keyring_delete(user)?,
    }

    if let Err(error) = remove_key_file(legacy_path) {
        return match restore_keyring_value(user, previous_key.as_deref()) {
            Ok(()) => Err(error),
            Err(rollback_error) => Err(format!(
                "{error}; failed to restore the previous credential: {rollback_error}"
            )),
        };
    }

    Ok(())
}

fn migrate_key_file_to_keyring(file_path: &std::path::Path, keyring_user: &str) {
    if let Ok(contents) = std::fs::read_to_string(file_path) {
        let key = contents.trim().to_string();
        if !key.is_empty() && keyring_set(keyring_user, &key).is_ok() {
            let _ = std::fs::remove_file(file_path);
        }
    }
}

fn keyring_user(provider: &LlmProvider) -> Result<String, String> {
    let name = serde_json::to_value(provider).map_err(|e| e.to_string())?;
    let name = name.as_str().ok_or("Unknown LLM provider")?;
    Ok(format!("llm-api-key-{name}"))
}

/// Decides which provider a key from the old shared entry belongs to. Keys without a
/// provider-specific prefix belong to the provider the user is working with.
fn legacy_key_owner(key: &str, current: &LlmProvider) -> LlmProvider {
    [
        ("sk-ant-", LlmProvider::Claude),
        ("sk-or-", LlmProvider::OpenRouter),
        ("sk-proj-", LlmProvider::OpenAi),
        ("AIza", LlmProvider::Gemini),
        ("xai-", LlmProvider::Grok),
    ]
    .into_iter()
    .find(|(prefix, _)| key.starts_with(prefix))
    .map_or_else(|| current.clone(), |(_, owner)| owner)
}

/// Moves the old shared key to its provider. The shared entry is only removed after the
/// key is stored, so a failed migration is retried on the next call.
fn migrate_legacy_api_key(current: &LlmProvider) -> Result<(), String> {
    let legacy_path = api_key_file_path()?;
    let legacy_key = match keyring_read(KEYRING_LEGACY_LLM_USER)? {
        Some(key) => key,
        None => match std::fs::read_to_string(&legacy_path) {
            Ok(contents) if !contents.trim().is_empty() => contents.trim().to_string(),
            _ => return Ok(()),
        },
    };
    let owner = keyring_user(&legacy_key_owner(&legacy_key, current))?;
    if keyring_read(&owner)?.is_none() {
        keyring_set(&owner, &legacy_key)?;
    }
    keyring_delete(KEYRING_LEGACY_LLM_USER)?;
    remove_key_file(&legacy_path)
}

pub(crate) fn set_api_key(provider: &LlmProvider, key: String) -> Result<(), String> {
    if provider.is_local() {
        return Err("Local LLM providers do not use an API key".into());
    }
    let key = key.trim().to_string();
    let user = keyring_user(provider)?;
    let mut cache = API_KEY_CACHE
        .lock()
        .map_err(|e| format!("Lock poisoned: {e}"))?;

    migrate_legacy_api_key(provider)?;
    if key.is_empty() {
        keyring_delete(&user)?;
        cache.remove(&user);
    } else {
        keyring_set(&user, &key)?;
        cache.insert(user, key);
    }
    Ok(())
}

pub(crate) fn has_api_key(provider: &LlmProvider) -> bool {
    get_api_key(provider).is_ok()
}

/// Returns the key stored for this provider, or an empty key for local providers.
pub(crate) fn get_api_key(provider: &LlmProvider) -> Result<String, String> {
    if provider.is_local() {
        return Ok(String::new());
    }
    let user = keyring_user(provider)?;
    let mut cache = API_KEY_CACHE
        .lock()
        .map_err(|e| format!("Lock poisoned: {e}"))?;
    if let Some(key) = cache.get(&user) {
        return Ok(key.clone());
    }
    if let Err(error) = migrate_legacy_api_key(provider) {
        eprintln!("[api_keys] Failed to migrate the shared LLM key: {error}");
    }
    let key =
        keyring_read(&user)?.ok_or("未設定此 LLM 供應商的 API Key。請在設定中填入 API Key。")?;
    cache.insert(user, key.clone());
    Ok(key)
}

pub(crate) fn set_stt_api_key(key: String) -> Result<(), String> {
    let key = key.trim().to_string();
    let path = stt_api_key_file_path()?;
    let mut cache = STT_API_KEY_CACHE
        .lock()
        .map_err(|e| format!("Lock poisoned: {e}"))?;

    if key.is_empty() {
        persist_key_and_remove_legacy(KEYRING_STT_USER, &path, None)?;
        *cache = None;
    } else {
        persist_key_and_remove_legacy(KEYRING_STT_USER, &path, Some(&key))?;
        *cache = Some(key);
    }
    Ok(())
}

pub(crate) fn has_stt_api_key() -> bool {
    if let Ok(guard) = STT_API_KEY_CACHE.lock() {
        if guard.is_some() {
            return true;
        }
    }
    get_stt_api_key().is_ok()
}

pub(crate) fn get_stt_api_key() -> Result<String, String> {
    if let Ok(guard) = STT_API_KEY_CACHE.lock() {
        if let Some(ref key) = *guard {
            return Ok(key.clone());
        }
    }
    if let Some(key) = keyring_get(KEYRING_STT_USER) {
        if let Ok(mut cache) = STT_API_KEY_CACHE.lock() {
            *cache = Some(key.clone());
        }
        return Ok(key);
    }
    if let Ok(path) = stt_api_key_file_path() {
        if path.is_file() {
            migrate_key_file_to_keyring(&path, KEYRING_STT_USER);
            if let Some(key) = keyring_get(KEYRING_STT_USER) {
                if let Ok(mut cache) = STT_API_KEY_CACHE.lock() {
                    *cache = Some(key.clone());
                }
                return Ok(key);
            }
        }
    }
    Err("未設定 OpenAI STT API Key。請在設定中填入 STT API Key。".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_key_goes_to_the_provider_its_format_names() {
        for (key, owner) in [
            ("sk-ant-api03-x", LlmProvider::Claude),
            ("sk-or-v1-x", LlmProvider::OpenRouter),
            ("sk-proj-x", LlmProvider::OpenAi),
            ("AIzaSyX", LlmProvider::Gemini),
            ("xai-x", LlmProvider::Grok),
            ("sk-0123456789", LlmProvider::Deepseek),
        ] {
            assert_eq!(legacy_key_owner(key, &LlmProvider::Deepseek), owner);
        }
    }

    #[test]
    fn local_providers_do_not_read_a_cloud_api_key() {
        for provider in [
            LlmProvider::Ollama,
            LlmProvider::LlamaCpp,
            LlmProvider::LmStudio,
        ] {
            assert_eq!(get_api_key(&provider), Ok(String::new()));
        }
    }
}
