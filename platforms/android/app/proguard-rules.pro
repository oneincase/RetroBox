-keep public class com.retrobox.MainActivity {
    *;
}

-keep class com.retrobox.SyncDialogs {
    *;
}

-keep class com.retrobox.security.CredentialBridge {
    *;
}

-keepclasseswithmembernames,includedescriptorclasses class * {
    native <methods>;
}
