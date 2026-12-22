#![cfg(target_os = "android")]

//! Android Keystore 凭据实现已迁至 `retrobox-platform::android::credentials`。
//! 本文件保留为兼容 shim，`mod android_credentials;` 引用方式不变。

pub use retrobox_platform::android::credentials::*;
