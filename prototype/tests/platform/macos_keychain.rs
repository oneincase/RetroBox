#![cfg(target_os = "macos")]

#[path = "../../src/credentials.rs"]
mod credentials;

use credentials::{CredentialStore, NativeCredentialStore};

#[test]
#[ignore = "requires an interactive macOS Keychain session"]
fn macos_keychain_round_trip() {
    let store = NativeCredentialStore::new("retrobox.test", "integration-test-device");
    store.delete("metadata_token").unwrap();
    store.set("metadata_token", "integration-secret").unwrap();
    assert_eq!(
        store.get("metadata_token").unwrap().as_deref(),
        Some("integration-secret")
    );
    store.delete("metadata_token").unwrap();
    assert_eq!(store.get("metadata_token").unwrap(), None);
}
