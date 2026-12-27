package com.retrobox.security;

import android.content.Context;
import android.content.SharedPreferences;
import android.security.keystore.KeyGenParameterSpec;
import android.security.keystore.KeyProperties;
import android.util.Base64;

import java.nio.charset.StandardCharsets;
import java.security.KeyStore;
import javax.crypto.Cipher;
import javax.crypto.KeyGenerator;
import javax.crypto.SecretKey;
import javax.crypto.spec.GCMParameterSpec;

public final class CredentialBridge {
    private static final String KEY_ALIAS = "retrobox.metadata.credentials.v1";
    private static final String PREFS = "retrobox_secure_credentials";

    private static SecretKey key(boolean create) throws Exception {
        KeyStore store = KeyStore.getInstance("AndroidKeyStore");
        store.load(null);
        if (!store.containsAlias(KEY_ALIAS)) {
            if (!create) throw new IllegalStateException("Missing credential key");
            KeyGenerator generator = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore");
            generator.init(new KeyGenParameterSpec.Builder(KEY_ALIAS, KeyProperties.PURPOSE_ENCRYPT | KeyProperties.PURPOSE_DECRYPT)
                    .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                    .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                    .build());
            generator.generateKey();
        }
        return ((KeyStore.SecretKeyEntry) store.getEntry(KEY_ALIAS, null)).getSecretKey();
    }

    public static synchronized String get(Context context, String service, String key) {
        try {
            String encoded = context.getSharedPreferences(PREFS, Context.MODE_PRIVATE).getString(service + ":" + key, null);
            if (encoded == null) return null;
            byte[] packed = Base64.decode(encoded, Base64.NO_WRAP);
            Cipher cipher = Cipher.getInstance("AES/GCM/NoPadding");
            cipher.init(Cipher.DECRYPT_MODE, key(false), new GCMParameterSpec(128, packed, 0, 12));
            return new String(cipher.doFinal(packed, 12, packed.length - 12), StandardCharsets.UTF_8);
        } catch (Exception failure) { throw new IllegalStateException("Credential operation failed", failure); }
    }

    public static synchronized String set(Context context, String service, String key, String value) {
        try {
            Cipher cipher = Cipher.getInstance("AES/GCM/NoPadding");
            SharedPreferences prefs = context.getSharedPreferences(PREFS, Context.MODE_PRIVATE);
            // An unreadable value is never treated as an empty slot.
            get(context, service, key);
            cipher.init(Cipher.ENCRYPT_MODE, key(prefs.getAll().isEmpty()));
            byte[] iv = cipher.getIV();
            byte[] encrypted = cipher.doFinal(value.getBytes(StandardCharsets.UTF_8));
            byte[] packed = new byte[iv.length + encrypted.length];
            System.arraycopy(iv, 0, packed, 0, iv.length);
            System.arraycopy(encrypted, 0, packed, iv.length, encrypted.length);
            persist(prefs, service + ":" + key, Base64.encodeToString(packed, Base64.NO_WRAP));
            return "ok";
        } catch (Exception failure) { throw new IllegalStateException("Credential operation failed", failure); }
    }

    private static void persist(SharedPreferences prefs, String name, String value) {
        String previous = prefs.getString(name, null);
        // commit also changes the in-memory view on disk failure. Restore it
        // before returning to any credential reader.
        try {
            if (!prefs.edit().putString(name, value).commit())
                throw new IllegalStateException("Credential persistence failed");
        } catch (RuntimeException failed) {
            prefs.edit().putString(name, previous).commit();
            throw failed;
        }
    }

    public static synchronized String delete(Context context, String service, String key) {
        persist(context.getSharedPreferences(PREFS, Context.MODE_PRIVATE), service + ":" + key, null);
        return "ok";
    }
}
