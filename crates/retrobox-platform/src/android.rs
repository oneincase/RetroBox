//! Android 平台模块：Keystore 凭据等实现按 `target_os = "android"` 编译。

#[cfg(target_os = "android")]
pub mod credentials;
