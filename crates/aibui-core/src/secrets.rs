//! Sichere API-Key-Verwaltung über den Ubuntu-Schlüsselbund (Secret Service / GNOME Keyring)
//! mit lesendem Fallback auf Umgebungsvariablen.
//!
//! API-Keys werden niemals geloggt oder in SQLite gespeichert.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use keyring_core::api::CredentialStoreApi;
use serde::{Deserialize, Serialize};
use zbus_secret_service_keyring_store::Store as SecretServiceStore;

use crate::CoreError;
use crate::provider::Provider;

const KEYRING_SERVICE: &str = "ai-batch-rusty-ui";

/// Schlüsselname im Ubuntu-Schlüsselbund für das Google-Drive-OAuth-Token (JSON).
pub const DRIVE_OAUTH_KEYRING_ACCOUNT: &str = "google-drive-oauth-token";

/// Lazily initialisierte Secret-Service-Verbindung (ohne Lock während D-Bus-I/O
/// und ohne dauerhaftes Cachen von Verbindungsfehlern, z. B. in Headless-CI).
static SECRET_SERVICE_STORE: Mutex<Option<Arc<SecretServiceStore>>> = Mutex::new(None);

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

    /// Liest ein benanntes Geheimnis (z. B. OAuth-Token für Google Drive) aus dem Speicher.
    fn get_named_secret(&self, _account: &str) -> Result<Option<String>, CoreError> {
        Ok(None)
    }

    /// Speichert ein benanntes Geheimnis sicher im Speicher.
    fn set_named_secret(&self, _account: &str, _value: &str) -> Result<(), CoreError> {
        Err(CoreError::Secret(
            "Benannte Geheimnisse werden von diesem Speicher nicht unterstützt.".to_string(),
        ))
    }

    /// Entfernt ein benanntes Geheimnis idempotent aus dem Speicher.
    fn delete_named_secret(&self, _account: &str) -> Result<(), CoreError> {
        Ok(())
    }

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

fn non_empty_secret(value: String) -> Option<String> {
    (!value.trim().is_empty()).then_some(value)
}

fn validate_secret_value<'a>(value: &'a str, label: &str) -> Result<&'a str, CoreError> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(CoreError::Validation(format!(
            "{label} darf nicht leer sein."
        )));
    }
    Ok(trimmed)
}

fn shared_secret_service_store() -> Result<Arc<SecretServiceStore>, CoreError> {
    let guard = SECRET_SERVICE_STORE
        .lock()
        .map_err(|_| CoreError::Secret("Interner Sperrfehler.".to_string()))?;
    if let Some(store) = guard.as_ref() {
        return Ok(Arc::clone(store));
    }
    drop(guard);

    let created = SecretServiceStore::new()
        .map_err(|err| CoreError::Secret(format!("Schlüsselbund nicht erreichbar: {err}")))?;
    let mut guard = SECRET_SERVICE_STORE
        .lock()
        .map_err(|_| CoreError::Secret("Interner Sperrfehler.".to_string()))?;
    Ok(Arc::clone(guard.get_or_insert(created)))
}

fn entry_in_store(
    store: &dyn CredentialStoreApi,
    service: &str,
    account: &str,
) -> Result<keyring_core::Entry, CoreError> {
    store
        .build(service, account, None)
        .map_err(|err| CoreError::Secret(format!("Schlüsselbund nicht erreichbar: {err}")))
}

fn read_keyring_password(
    store: &dyn CredentialStoreApi,
    service: &str,
    account: &str,
) -> Option<String> {
    // Kein laufender Secret-Service (z. B. Headless-CI): sauber auf Env-Var zurückfallen.
    entry_in_store(store, service, account)
        .ok()?
        .get_password()
        .ok()
        .and_then(non_empty_secret)
}

fn read_env_api_key(provider: Provider) -> Option<String> {
    std::env::var(provider.env_var_name())
        .ok()
        .and_then(non_empty_secret)
}

fn write_named_keyring_password(
    store: &dyn CredentialStoreApi,
    service: &str,
    account: &str,
    label: &str,
    value: &str,
) -> Result<(), CoreError> {
    let trimmed = validate_secret_value(value, label)?;
    let entry = entry_in_store(store, service, account)?;
    entry.set_password(trimmed).map_err(|err| {
        CoreError::Secret(format!(
            "{label} konnte nicht im Schlüsselbund gespeichert werden: {err}"
        ))
    })
}

fn delete_named_keyring_password(
    store: &dyn CredentialStoreApi,
    service: &str,
    account: &str,
    label: &str,
) -> Result<(), CoreError> {
    let entry = entry_in_store(store, service, account)?;
    match entry.delete_credential() {
        Ok(()) | Err(keyring_core::Error::NoEntry) => Ok(()),
        Err(err) => Err(CoreError::Secret(format!(
            "{label} konnte nicht entfernt werden: {err}"
        ))),
    }
}

fn write_keyring_password(
    store: &dyn CredentialStoreApi,
    service: &str,
    provider: Provider,
    value: &str,
) -> Result<(), CoreError> {
    let label = format!("API-Key für {}", provider.display_name());
    write_named_keyring_password(store, service, provider.keyring_account(), &label, value)
}

fn delete_keyring_password(
    store: &dyn CredentialStoreApi,
    service: &str,
    provider: Provider,
) -> Result<(), CoreError> {
    let label = format!("API-Key für {}", provider.display_name());
    delete_named_keyring_password(store, service, provider.keyring_account(), &label)
}

/// Produktiver Speicher: Ubuntu Secret Service (`keyring-core` + `zbus-secret-service-keyring-store`)
/// + Env-Var-Fallback.
#[derive(Debug, Default)]
pub struct SystemSecretStore;

impl SecretStore for SystemSecretStore {
    fn get_api_key(&self, provider: Provider) -> Result<Option<(String, KeySource)>, CoreError> {
        let found = shared_secret_service_store()
            .ok()
            .and_then(|store| {
                read_keyring_password(store.as_ref(), KEYRING_SERVICE, provider.keyring_account())
            })
            .map(|secret| (secret, KeySource::Keyring))
            .or_else(|| read_env_api_key(provider).map(|val| (val, KeySource::Environment)));
        Ok(found)
    }

    fn set_api_key(&self, provider: Provider, value: &str) -> Result<(), CoreError> {
        let trimmed = validate_secret_value(value, "API-Key")?;
        let store = shared_secret_service_store()?;
        write_keyring_password(store.as_ref(), KEYRING_SERVICE, provider, trimmed)
    }

    fn delete_api_key(&self, provider: Provider) -> Result<(), CoreError> {
        let store = shared_secret_service_store()?;
        delete_keyring_password(store.as_ref(), KEYRING_SERVICE, provider)
    }

    fn get_named_secret(&self, account: &str) -> Result<Option<String>, CoreError> {
        Ok(shared_secret_service_store()
            .ok()
            .and_then(|store| read_keyring_password(store.as_ref(), KEYRING_SERVICE, account)))
    }

    fn set_named_secret(&self, account: &str, value: &str) -> Result<(), CoreError> {
        let trimmed = validate_secret_value(value, "Geheimnis")?;
        let store = shared_secret_service_store()?;
        write_named_keyring_password(
            store.as_ref(),
            KEYRING_SERVICE,
            account,
            "Geheimnis",
            trimmed,
        )
    }

    fn delete_named_secret(&self, account: &str) -> Result<(), CoreError> {
        let store = shared_secret_service_store()?;
        delete_named_keyring_password(store.as_ref(), KEYRING_SERVICE, account, "Geheimnis")
    }
}

/// Flüchtiger In-Memory-Speicher für Offline-Unit-Tests.
#[derive(Debug, Default)]
pub struct InMemorySecretStore {
    keys: Mutex<BTreeMap<Provider, String>>,
    named: Mutex<BTreeMap<String, String>>,
    env_fallback: BTreeMap<Provider, String>,
}

impl InMemorySecretStore {
    pub fn with_env_fallback(env_fallback: BTreeMap<Provider, String>) -> Self {
        Self {
            keys: Mutex::new(BTreeMap::new()),
            named: Mutex::new(BTreeMap::new()),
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
        let trimmed = validate_secret_value(value, "API-Key")?;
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

    fn get_named_secret(&self, account: &str) -> Result<Option<String>, CoreError> {
        let guard = self
            .named
            .lock()
            .map_err(|_| CoreError::Secret("Interner Sperrfehler.".to_string()))?;
        Ok(guard.get(account).cloned())
    }

    fn set_named_secret(&self, account: &str, value: &str) -> Result<(), CoreError> {
        let trimmed = validate_secret_value(value, "Geheimnis")?;
        let mut guard = self
            .named
            .lock()
            .map_err(|_| CoreError::Secret("Interner Sperrfehler.".to_string()))?;
        guard.insert(account.to_string(), trimmed.to_string());
        Ok(())
    }

    fn delete_named_secret(&self, account: &str) -> Result<(), CoreError> {
        let mut guard = self
            .named
            .lock()
            .map_err(|_| CoreError::Secret("Interner Sperrfehler.".to_string()))?;
        guard.remove(account);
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

    #[test]
    fn keyring_helpers_roundtrip_trim_and_idempotent_delete_with_mock_store() {
        let store = keyring_core::mock::Store::new().unwrap();
        assert_eq!(
            read_keyring_password(
                store.as_ref(),
                KEYRING_SERVICE,
                Provider::Gemini.keyring_account()
            ),
            None
        );

        let err = write_keyring_password(store.as_ref(), KEYRING_SERVICE, Provider::OpenAi, "   ")
            .unwrap_err();
        assert!(matches!(err, CoreError::Validation(_)));

        write_keyring_password(
            store.as_ref(),
            KEYRING_SERVICE,
            Provider::Gemini,
            "  mock-secret  ",
        )
        .unwrap();
        assert_eq!(
            read_keyring_password(
                store.as_ref(),
                KEYRING_SERVICE,
                Provider::Gemini.keyring_account()
            ),
            Some("mock-secret".to_string())
        );

        delete_keyring_password(store.as_ref(), KEYRING_SERVICE, Provider::Gemini).unwrap();
        assert_eq!(
            read_keyring_password(
                store.as_ref(),
                KEYRING_SERVICE,
                Provider::Gemini.keyring_account()
            ),
            None
        );
        // Zweites Löschen (NoEntry) bleibt idempotent erfolgreich.
        delete_keyring_password(store.as_ref(), KEYRING_SERVICE, Provider::Gemini).unwrap();
    }

    #[test]
    fn keyring_helpers_ignore_blank_values_and_handle_store_errors() {
        let store = keyring_core::mock::Store::new().unwrap();
        let entry = entry_in_store(
            store.as_ref(),
            KEYRING_SERVICE,
            Provider::Claude.keyring_account(),
        )
        .unwrap();
        entry.set_password("   ").unwrap();
        assert_eq!(
            read_keyring_password(
                store.as_ref(),
                KEYRING_SERVICE,
                Provider::Claude.keyring_account()
            ),
            None
        );

        let mock_cred: &keyring_core::mock::Cred = entry.as_any().downcast_ref().unwrap();
        mock_cred.set_error(keyring_core::Error::NoStorageAccess(Box::new(
            std::io::Error::other("Schlüsselbund gesperrt"),
        )));
        assert_eq!(
            read_keyring_password(
                store.as_ref(),
                KEYRING_SERVICE,
                Provider::Claude.keyring_account()
            ),
            None
        );

        mock_cred.set_error(keyring_core::Error::NoStorageAccess(Box::new(
            std::io::Error::other("Schlüsselbund gesperrt"),
        )));
        let write_err =
            write_keyring_password(store.as_ref(), KEYRING_SERVICE, Provider::Claude, "abc")
                .unwrap_err();
        assert!(
            matches!(write_err, CoreError::Secret(ref msg) if msg.contains("Claude")),
            "Unerwarteter Fehler: {write_err:?}"
        );

        mock_cred.set_error(keyring_core::Error::NoStorageAccess(Box::new(
            std::io::Error::other("Schlüsselbund gesperrt"),
        )));
        let delete_err =
            delete_keyring_password(store.as_ref(), KEYRING_SERVICE, Provider::Claude).unwrap_err();
        assert!(
            matches!(delete_err, CoreError::Secret(ref msg) if msg.contains("Claude")),
            "Unerwarteter Fehler: {delete_err:?}"
        );
    }

    #[test]
    fn named_secret_roundtrip_in_memory_and_mock_keyring() {
        let mem = InMemorySecretStore::default();
        assert_eq!(
            mem.get_named_secret(DRIVE_OAUTH_KEYRING_ACCOUNT).unwrap(),
            None
        );
        assert!(
            mem.set_named_secret(DRIVE_OAUTH_KEYRING_ACCOUNT, "   ")
                .is_err()
        );
        mem.set_named_secret(DRIVE_OAUTH_KEYRING_ACCOUNT, "  {\"ok\":true}  ")
            .unwrap();
        assert_eq!(
            mem.get_named_secret(DRIVE_OAUTH_KEYRING_ACCOUNT).unwrap(),
            Some("{\"ok\":true}".to_string())
        );
        mem.delete_named_secret(DRIVE_OAUTH_KEYRING_ACCOUNT)
            .unwrap();
        assert_eq!(
            mem.get_named_secret(DRIVE_OAUTH_KEYRING_ACCOUNT).unwrap(),
            None
        );

        let store = keyring_core::mock::Store::new().unwrap();
        write_named_keyring_password(
            store.as_ref(),
            KEYRING_SERVICE,
            DRIVE_OAUTH_KEYRING_ACCOUNT,
            "Google-Drive-Token",
            "  tok-123  ",
        )
        .unwrap();
        assert_eq!(
            read_keyring_password(store.as_ref(), KEYRING_SERVICE, DRIVE_OAUTH_KEYRING_ACCOUNT),
            Some("tok-123".to_string())
        );
        delete_named_keyring_password(
            store.as_ref(),
            KEYRING_SERVICE,
            DRIVE_OAUTH_KEYRING_ACCOUNT,
            "Google-Drive-Token",
        )
        .unwrap();
        assert_eq!(
            read_keyring_password(store.as_ref(), KEYRING_SERVICE, DRIVE_OAUTH_KEYRING_ACCOUNT),
            None
        );
        delete_named_keyring_password(
            store.as_ref(),
            KEYRING_SERVICE,
            DRIVE_OAUTH_KEYRING_ACCOUNT,
            "Google-Drive-Token",
        )
        .unwrap();
    }

    #[test]
    fn system_secret_store_rejects_empty_key_without_accessing_keyring() {
        let store = SystemSecretStore;
        let err = store.set_api_key(Provider::OpenAi, "   ").unwrap_err();
        assert!(matches!(err, CoreError::Validation(_)));
        let named_err = store
            .set_named_secret(DRIVE_OAUTH_KEYRING_ACCOUNT, "   ")
            .unwrap_err();
        assert!(matches!(named_err, CoreError::Validation(_)));
    }

    #[test]
    #[ignore = "benötigt laufenden Ubuntu-Schlüsselbund (Secret Service)"]
    fn live_ubuntu_secret_service_roundtrip_and_tokio_compat() {
        const SELFTEST_SERVICE: &str = "ai-batch-rusty-ui-keyring-selftest";
        struct Cleanup<'a> {
            store: &'a SecretServiceStore,
            account: &'a str,
        }
        impl Drop for Cleanup<'_> {
            fn drop(&mut self) {
                if let Ok(entry) = self.store.build(SELFTEST_SERVICE, self.account, None) {
                    let _ = entry.delete_credential();
                }
            }
        }

        let account = format!("selftest-{}", std::process::id());
        let store = shared_secret_service_store().expect("Secret Service verbinden");
        let _cleanup = Cleanup {
            store: store.as_ref(),
            account: &account,
        };

        let entry = entry_in_store(store.as_ref(), SELFTEST_SERVICE, &account)
            .expect("Selftest-Entry erzeugen");
        entry.set_password("sync-initial").expect("sync schreiben");
        assert_eq!(
            read_keyring_password(store.as_ref(), SELFTEST_SERVICE, &account),
            Some("sync-initial".to_string())
        );

        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("Tokio-Runtime starten");
        rt.block_on(async {
            let store_async = shared_secret_service_store().expect("Store im Tokio-Kontext");
            let entry_async = entry_in_store(store_async.as_ref(), SELFTEST_SERVICE, &account)
                .expect("Entry im Tokio-Kontext");
            entry_async
                .set_password("tokio-updated")
                .expect("unter Tokio überschreiben");
            assert_eq!(
                read_keyring_password(store_async.as_ref(), SELFTEST_SERVICE, &account),
                Some("tokio-updated".to_string())
            );
            entry_async
                .delete_credential()
                .expect("unter Tokio löschen");
            assert!(matches!(
                entry_async.delete_credential(),
                Err(keyring_core::Error::NoEntry)
            ));
        });

        assert_eq!(
            read_keyring_password(store.as_ref(), SELFTEST_SERVICE, &account),
            None
        );
    }
}
