//! Sichere API-Key-Verwaltung über den Ubuntu-Schlüsselbund (Secret Service / GNOME Keyring)
//! mit lesendem Fallback auf Umgebungsvariablen.
//!
//! API-Keys werden niemals geloggt oder in SQLite gespeichert.

use std::collections::BTreeMap;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use crate::CoreError;
use crate::provider::Provider;

const KEYRING_SERVICE: &str = "ai-batch-rusty-ui";

/// Quelle eines aktiven API-Keys (für die Anzeige ohne Preisgabe des Schlüssels).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum KeySource {
    Keyring,
    Environment,
    Memory,
}

/// Konfigurationsstatus eines Anbieter-Keys.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyStatus {
    pub provider: Provider,
    pub display_name: String,
    pub env_var_name: String,
    pub configured: bool,
    pub source: Option<KeySource>,
}

/// Abstraktion über den Schlüsselbund für testbare Offline-Unit-Tests.
pub trait SecretStore: Send + Sync {
    fn get_api_key(&self, provider: Provider) -> Result<Option<(String, KeySource)>, CoreError>;
    fn set_api_key(&self, provider: Provider, value: &str) -> Result<(), CoreError>;
    fn delete_api_key(&self, provider: Provider) -> Result<(), CoreError>;

    fn key_status(&self, provider: Provider) -> KeyStatus {
        let found = self.get_api_key(provider).ok().flatten();
        KeyStatus {
            provider,
            display_name: provider.display_name().to_string(),
            env_var_name: provider.env_var_name().to_string(),
            configured: found.is_some(),
            source: found.map(|(_, src)| src),
        }
    }
}

/// Produktiver Speicher: Ubuntu Secret Service (`keyring`) + Env-Var-Fallback.
#[derive(Debug, Default)]
pub struct SystemSecretStore;

impl SystemSecretStore {
    fn entry(provider: Provider) -> Result<keyring::Entry, CoreError> {
        keyring::Entry::new(KEYRING_SERVICE, provider.keyring_account())
            .map_err(|err| CoreError::Secret(format!("Schlüsselbund nicht erreichbar: {err}")))
    }
}

impl SecretStore for SystemSecretStore {
    fn get_api_key(&self, provider: Provider) -> Result<Option<(String, KeySource)>, CoreError> {
        if let Ok(entry) = Self::entry(provider) {
            match entry.get_password() {
                Ok(secret) if !secret.trim().is_empty() => {
                    return Ok(Some((secret, KeySource::Keyring)));
                }
                Ok(_) | Err(keyring::Error::NoEntry) => {}
                Err(_) => {
                    // Kein laufender Secret-Service (z. B. Headless-CI): sauber auf Env-Var zurückfallen.
                }
            }
        }

        if let Ok(val) = std::env::var(provider.env_var_name())
            && !val.trim().is_empty()
        {
            return Ok(Some((val, KeySource::Environment)));
        }

        Ok(None)
    }

    fn set_api_key(&self, provider: Provider, value: &str) -> Result<(), CoreError> {
        let trimmed = value.trim();
        if trimmed.is_empty() {
            return Err(CoreError::Validation(
                "API-Key darf nicht leer sein.".to_string(),
            ));
        }
        let entry = Self::entry(provider)?;
        entry.set_password(trimmed).map_err(|err| {
            CoreError::Secret(format!(
                "API-Key für {} konnte nicht im Schlüsselbund gespeichert werden: {err}",
                provider.display_name()
            ))
        })
    }

    fn delete_api_key(&self, provider: Provider) -> Result<(), CoreError> {
        let entry = Self::entry(provider)?;
        match entry.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(err) => Err(CoreError::Secret(format!(
                "API-Key für {} konnte nicht entfernt werden: {err}",
                provider.display_name()
            ))),
        }
    }
}

/// Flüchtiger In-Memory-Speicher für Offline-Unit-Tests.
#[derive(Debug, Default)]
pub struct InMemorySecretStore {
    keys: Mutex<BTreeMap<Provider, String>>,
    env_fallback: BTreeMap<Provider, String>,
}

impl InMemorySecretStore {
    pub fn with_env_fallback(env_fallback: BTreeMap<Provider, String>) -> Self {
        Self {
            keys: Mutex::new(BTreeMap::new()),
            env_fallback,
        }
    }
}

impl SecretStore for InMemorySecretStore {
    fn get_api_key(&self, provider: Provider) -> Result<Option<(String, KeySource)>, CoreError> {
        let guard = self
            .keys
            .lock()
            .map_err(|_| CoreError::Secret("Interner Sperrfehler.".to_string()))?;
        if let Some(secret) = guard.get(&provider) {
            return Ok(Some((secret.clone(), KeySource::Memory)));
        }
        if let Some(env_val) = self.env_fallback.get(&provider)
            && !env_val.trim().is_empty()
        {
            return Ok(Some((env_val.clone(), KeySource::Environment)));
        }
        Ok(None)
    }

    fn set_api_key(&self, provider: Provider, value: &str) -> Result<(), CoreError> {
        let trimmed = value.trim();
        if trimmed.is_empty() {
            return Err(CoreError::Validation(
                "API-Key darf nicht leer sein.".to_string(),
            ));
        }
        let mut guard = self
            .keys
            .lock()
            .map_err(|_| CoreError::Secret("Interner Sperrfehler.".to_string()))?;
        guard.insert(provider, trimmed.to_string());
        Ok(())
    }

    fn delete_api_key(&self, provider: Provider) -> Result<(), CoreError> {
        let mut guard = self
            .keys
            .lock()
            .map_err(|_| CoreError::Secret("Interner Sperrfehler.".to_string()))?;
        guard.remove(&provider);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_secret_store_prefers_stored_key_over_env_fallback() {
        let mut env = BTreeMap::new();
        env.insert(Provider::Gemini, "env-value".to_string());
        let store = InMemorySecretStore::with_env_fallback(env);

        assert_eq!(
            store.key_status(Provider::Gemini).source,
            Some(KeySource::Environment)
        );
        assert!(!store.key_status(Provider::OpenAi).configured);

        store.set_api_key(Provider::Gemini, "stored-value").unwrap();
        let (val, src) = store.get_api_key(Provider::Gemini).unwrap().unwrap();
        assert_eq!(val, "stored-value");
        assert_eq!(src, KeySource::Memory);

        assert!(store.set_api_key(Provider::OpenAi, "   ").is_err());

        store.delete_api_key(Provider::Gemini).unwrap();
        assert_eq!(
            store.key_status(Provider::Gemini).source,
            Some(KeySource::Environment)
        );
    }
}
