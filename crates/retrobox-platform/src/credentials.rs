//! 平台凭据存储实现：macOS Keychain / Windows 凭据管理器 / Linux Secret Service
//!（基于 `keyring` crate）与环境变量回退。
//! `CredentialStore` 端口定义见 `retrobox-domain::credentials`。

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

    /// 探测当前平台原生安全凭据存储（macOS Keychain / Windows Credential Manager /
    /// Linux Secret Service）是否可用；不可用时（例如无密钥环守护进程的精简 Linux）返回 false。
    pub fn is_native_keyring_available(&self) -> bool {
        if !(cfg!(target_os = "macos")
            || cfg!(target_os = "windows")
            || cfg!(all(target_os = "linux", not(target_env = "ohos"))))
        {
            return false;
        }
        self.get("__retrobox_probe__").is_ok()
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

#[cfg(target_os = "android")]
pub fn default_store(
    env: &mut jni::JNIEnv<'_>,
    context: &jni::objects::JObject<'_>,
) -> jni::errors::Result<crate::android::credentials::AndroidKeystoreStore> {
    crate::android::credentials::AndroidKeystoreStore::from_vm_and_context(env, context)
}

#[cfg(not(target_os = "android"))]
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
