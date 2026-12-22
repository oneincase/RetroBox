//! 凭据存储的领域端口：实现由平台层提供（macOS Keychain、Android
//! Keystore、环境变量回退等），服务层只依赖本接口。

#[allow(dead_code)]
pub trait CredentialStore: Send + Sync {
    fn get(&self, key: &str) -> Result<Option<String>, String>;
    fn set(&self, key: &str, value: &str) -> Result<(), String>;
    fn delete(&self, key: &str) -> Result<(), String>;

    /// 若存储缺省该键，则从 `RETROBOX_METADATA_<KEY>` 环境变量迁移一次。
    /// 原为 NativeCredentialStore 的固有方法；拆分后作为 trait 提供方法，
    /// 使注入的调用方（元数据客户端）无需感知具体实现。
    fn migrate_from_environment(&self, key: &str) {
        if self.get(key).ok().flatten().is_some() {
            return;
        }
        if let Ok(value) = std::env::var(format!("RETROBOX_METADATA_{}", key.to_ascii_uppercase()))
        {
            let _ = self.set(key, &value);
        }
    }
}
