//! `CredentialStore` 端口已迁至 `retrobox-domain::credentials`（领域接口，
//! 服务层只依赖 trait）。平台实现（Keychain / 环境变量回退）保留在
//! prototype，后续随平台适配层迁往 `retrobox-platform`。

use std::env;

pub use retrobox_domain::credentials::CredentialStore;

#[derive(Clone, Debug)]
pub struct NativeCredentialStore {
    service: String,
    account: String,
}

impl NativeCredentialStore {
    pub fn new(service: impl Into<String>, account: impl Into<String>) -> Self {
        Self {
            service: service.into(),
            account: account.into(),
        }
    }
}

impl CredentialStore for NativeCredentialStore {
    fn get(&self, key: &str) -> Result<Option<String>, String> {
        let entry = keyring::Entry::new(&format!("{}.{key}", self.service), &self.account)
            .map_err(|e| e.to_string())?;
        match entry.get_password() {
            Ok(value) => Ok(Some(value)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(error) => Err(error.to_string()),
        }
    }

    fn set(&self, key: &str, value: &str) -> Result<(), String> {
        let entry = keyring::Entry::new(&format!("{}.{key}", self.service), &self.account)
            .map_err(|e| e.to_string())?;
        entry.set_password(value).map_err(|e| e.to_string())
    }

    fn delete(&self, key: &str) -> Result<(), String> {
        let entry = keyring::Entry::new(&format!("{}.{key}", self.service), &self.account)
            .map_err(|e| e.to_string())?;
        match entry.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(error) => Err(error.to_string()),
        }
    }
}

#[allow(dead_code)]
#[derive(Clone, Debug, Default)]
pub struct EnvironmentCredentialStore;

impl CredentialStore for EnvironmentCredentialStore {
    fn get(&self, key: &str) -> Result<Option<String>, String> {
        Ok(env::var(format!("RETROBOX_METADATA_{}", key.to_ascii_uppercase())).ok())
    }
    fn set(&self, _key: &str, _value: &str) -> Result<(), String> {
        Err("environment credentials are read-only".into())
    }
    fn delete(&self, _key: &str) -> Result<(), String> {
        Ok(())
    }
}

pub fn default_store() -> NativeCredentialStore {
    let account =
        env::var("RETROBOX_CREDENTIAL_ACCOUNT").unwrap_or_else(|_| "default-device".into());
    NativeCredentialStore::new("retrobox.metadata", account)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn environment_store_reads_development_fallback() {
        env::set_var("RETROBOX_METADATA_TOKEN", "test-token");
        assert_eq!(
            EnvironmentCredentialStore.get("token").unwrap().as_deref(),
            Some("test-token")
        );
        env::remove_var("RETROBOX_METADATA_TOKEN");
    }
}
