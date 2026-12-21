# Android Keystore bridge

The Rust Android build calls the Java class `com.retrobox.security.CredentialBridge` through JNI. The host APK packages the Java source under `app/src/main/java` and passes the application context and `JavaVM` to `AndroidKeystoreStore::from_vm_and_context`.

The bridge stores encrypted values in Android `SharedPreferences`, with the encryption key generated and held by Android Keystore. The Rust layer never writes the key material to disk.

Run the device integration tests with an Android target and an APK shell that registers the bridge:

```bash
cargo test --target aarch64-linux-android --test android_credentials -- --ignored
```

Build and run the APK instrumentation suite with the Android SDK and a connected device:

```bash
gradle :app:assembleDebug
gradle :app:connectedDebugAndroidTest
```

The instrumented tests cover credential migration, authentication failure without cache creation, and offline cache readability. This workspace does not vendor the Gradle wrapper or Android SDK.
