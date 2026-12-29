-keep public class com.retrobox.MainActivity {
    *;
}

-keep class com.retrobox.security.CredentialBridge {
    *;
}

-keep class com.retrobox.j2me.** {
    *;
}

-keepclasseswithmembernames,includedescriptorclasses class * {
    native <methods>;
}
