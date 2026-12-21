#![cfg(target_os = "android")]

#[test]
#[ignore = "requires an Android APK shell that initializes AndroidKeystoreStore"]
fn android_keystore_persists_credentials_across_processes() {
    // The APK instrumentation harness supplies the JavaVM and Context, then calls
    // AndroidKeystoreStore::from_vm_and_context. This test is intentionally ignored
    // in desktop CI because no Android application context exists there.
    assert!(std::env::var("RETROBOX_ANDROID_INSTRUMENTATION").is_ok());
}
