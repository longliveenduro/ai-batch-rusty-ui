//! Factory zum Erzeugen konkreter [`BatchProvider`]-Instanzen aus dem [`SecretStore`].
//!
//! API-Keys werden ausschließlich über den injizierten [`SecretStore`] (GNOME Keyring
//! bzw. Umgebungsvariable) gelesen und niemals in SQLite oder Logs gespeichert.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;

use crate::CoreError;
use crate::file_cache::FileCacheStore;
use crate::gemini::GeminiProvider;
use crate::naming::{AutoNameConfig, LabelChoice};
use crate::provider::{BatchProvider, ExecutionMode, Provider};
use crate::secrets::SecretStore;

/// Schnittstelle zum Erzeugen kurzer Verlaufstitel aus Prompts (austauschbar in Tests).
#[async_trait]
pub trait JobNamer: Send + Sync {
    async fn choose_job_label(
        &self,
        typed: &str,
        provider: Provider,
        mode: ExecutionMode,
        prompts: &[String],
        auto_enabled: bool,
        config: &AutoNameConfig,
    ) -> LabelChoice;

    async fn generate_job_name(
        &self,
        prompts: &[String],
        config: &AutoNameConfig,
    ) -> Result<String, CoreError>;
}

/// Schnittstelle zum bedarfsweisen Erzeugen eines Anbieters (austauschbar in Tests).
pub trait ProviderFactory: Send + Sync {
    fn create(&self, provider: Provider) -> Result<Arc<dyn BatchProvider>, CoreError>;

    /// Liefert optional einen Namensgenerator (`Ok(None)`, falls kein Gemini-API-Key hinterlegt ist).
    fn create_namer(&self) -> Result<Option<Arc<dyn JobNamer>>, CoreError> {
        Ok(None)
    }
}

/// Deutsche Fehlermeldung, wenn für einen Anbieter kein API-Key hinterlegt ist.
pub fn missing_key_message(provider: Provider) -> String {
    format!(
        "Für {} ist kein API-Key hinterlegt. Trage ihn im Tab „Import & Einstellungen“ ein oder setze {}.",
        provider.display_name(),
        provider.env_var_name()
    )
}

/// Deutsche Fehlermeldung für Anbieter, deren Provider-Implementierung noch aussteht.
pub fn unready_provider_message(provider: Provider) -> String {
    match provider {
        Provider::OpenAi => {
            "Der OpenAI-Provider ist noch nicht angebunden (folgt mit Issue #4).".to_string()
        }
        Provider::Claude => {
            "Der Claude-Provider ist noch nicht angebunden (folgt mit Issue #5).".to_string()
        }
        Provider::Gemini => "Der Gemini-Provider ist noch nicht angebunden.".to_string(),
    }
}

/// Produktive Provider-Factory auf Basis von [`SecretStore`] und [`FileCacheStore`].
pub struct DefaultProviderFactory<S: SecretStore> {
    secrets: S,
    cache: Arc<dyn FileCacheStore>,
    data_dir: PathBuf,
}

impl<S: SecretStore> DefaultProviderFactory<S> {
    pub fn new(secrets: S, cache: Arc<dyn FileCacheStore>, data_dir: PathBuf) -> Self {
        Self {
            secrets,
            cache,
            data_dir,
        }
    }

    fn require_key(&self, provider: Provider) -> Result<String, CoreError> {
        let Some((key, _source)) = self.secrets.get_api_key(provider)? else {
            return Err(CoreError::Validation(missing_key_message(provider)));
        };
        if key.trim().is_empty() {
            return Err(CoreError::Validation(missing_key_message(provider)));
        }
        Ok(key)
    }
}

/// Erzeugt optional einen Gemini-basierten Namensgenerator aus dem [`SecretStore`].
pub(crate) fn create_gemini_namer<S: SecretStore>(
    secrets: &S,
    cache: &Arc<dyn FileCacheStore>,
    data_dir: &Path,
) -> Result<Option<Arc<dyn JobNamer>>, CoreError> {
    let Some((key, _source)) = secrets.get_api_key(Provider::Gemini)? else {
        return Ok(None);
    };
    if key.trim().is_empty() {
        return Ok(None);
    }
    let client = GeminiProvider::new(key, Arc::clone(cache), data_dir.to_path_buf())?;
    Ok(Some(Arc::new(client)))
}

impl<S: SecretStore> ProviderFactory for DefaultProviderFactory<S> {
    fn create(&self, provider: Provider) -> Result<Arc<dyn BatchProvider>, CoreError> {
        match provider {
            Provider::Gemini => {
                let api_key = self.require_key(Provider::Gemini)?;
                let client =
                    GeminiProvider::new(api_key, Arc::clone(&self.cache), self.data_dir.clone())?;
                Ok(Arc::new(client))
            }
            Provider::OpenAi | Provider::Claude => {
                Err(CoreError::Validation(unready_provider_message(provider)))
            }
        }
    }

    fn create_namer(&self) -> Result<Option<Arc<dyn JobNamer>>, CoreError> {
        create_gemini_namer(&self.secrets, &self.cache, &self.data_dir)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;
    use crate::file_cache::SharedJobStoreCache;
    use crate::secrets::InMemorySecretStore;
    use crate::storage::JobStore;

    fn make_cache() -> Arc<dyn FileCacheStore> {
        let store = Arc::new(Mutex::new(JobStore::open_in_memory().unwrap()));
        Arc::new(SharedJobStoreCache::new(store))
    }

    #[test]
    fn creates_gemini_only_when_api_key_is_present() {
        let dir = tempfile::tempdir().unwrap();
        let empty = InMemorySecretStore::default();
        let factory = DefaultProviderFactory::new(empty, make_cache(), dir.path().to_path_buf());
        let err = factory.create(Provider::Gemini).err().unwrap();
        assert!(err.to_string().contains("GEMINI_API_KEY"));

        let filled = InMemorySecretStore::default();
        filled
            .set_api_key(Provider::Gemini, "test-key-123")
            .unwrap();
        let factory = DefaultProviderFactory::new(filled, make_cache(), dir.path().to_path_buf());
        let provider = factory.create(Provider::Gemini).unwrap();
        assert_eq!(provider.provider(), Provider::Gemini);
    }

    #[test]
    fn reports_issue_reference_for_unready_providers() {
        let dir = tempfile::tempdir().unwrap();
        let secrets = InMemorySecretStore::default();
        let factory = DefaultProviderFactory::new(secrets, make_cache(), dir.path().to_path_buf());

        let openai_err = factory.create(Provider::OpenAi).err().unwrap().to_string();
        assert!(openai_err.contains("#4"));

        let claude_err = factory.create(Provider::Claude).err().unwrap().to_string();
        assert!(claude_err.contains("#5"));
    }

    #[test]
    fn creates_namer_only_when_gemini_key_is_present() {
        struct BlankKeyStore;
        impl SecretStore for BlankKeyStore {
            fn get_api_key(
                &self,
                _provider: Provider,
            ) -> Result<Option<(String, crate::KeySource)>, CoreError> {
                Ok(Some(("   ".to_string(), crate::KeySource::Memory)))
            }
            fn set_api_key(&self, _provider: Provider, _value: &str) -> Result<(), CoreError> {
                Ok(())
            }
            fn delete_api_key(&self, _provider: Provider) -> Result<(), CoreError> {
                Ok(())
            }
        }

        let dir = tempfile::tempdir().unwrap();
        let empty = InMemorySecretStore::default();
        let factory = DefaultProviderFactory::new(empty, make_cache(), dir.path().to_path_buf());
        assert!(factory.create_namer().unwrap().is_none());

        let factory =
            DefaultProviderFactory::new(BlankKeyStore, make_cache(), dir.path().to_path_buf());
        assert!(factory.create_namer().unwrap().is_none());

        let filled = InMemorySecretStore::default();
        filled
            .set_api_key(Provider::Gemini, "test-key-123")
            .unwrap();
        let factory = DefaultProviderFactory::new(filled, make_cache(), dir.path().to_path_buf());
        assert!(factory.create_namer().unwrap().is_some());
    }
}
