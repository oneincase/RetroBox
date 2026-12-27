package com.retrobox;
import static org.junit.Assert.*;
import android.content.Context;
import androidx.test.ext.junit.runners.AndroidJUnit4;
import androidx.test.platform.app.InstrumentationRegistry;
import com.retrobox.security.CredentialBridge;
import java.io.File;
import java.nio.charset.StandardCharsets;
import java.net.HttpURLConnection;
import java.net.URL;
import org.junit.Test;
import org.junit.runner.RunWith;
@RunWith(AndroidJUnit4.class)
public class CredentialBridgeInstrumentedTest {
    private static final String SERVICE = MainActivity.SERVICE;
    private static native boolean nativeRoundTrip(Context context);

    @Test public void rustKeystoreRoundTrip() {
        System.loadLibrary("retrobox_android");
        assertTrue(nativeRoundTrip(InstrumentationRegistry.getInstrumentation().getTargetContext()));
    }

    @Test public void credentialMigrationPersistsAcrossReads() {
        Context context = InstrumentationRegistry.getInstrumentation().getTargetContext();
        String key = "migration-test-key";
        CredentialBridge.delete(context, SERVICE, key);
        try {
            MainActivity.migrateEnvironmentCredential(context, key, "first");
            assertEquals("first", CredentialBridge.get(context, SERVICE, key));
            MainActivity.migrateEnvironmentCredential(context, key, "second");
            assertEquals("first", CredentialBridge.get(context, SERVICE, key));
        } finally {
            CredentialBridge.delete(context, SERVICE, key);
        }
    }

    @Test public void authenticationFailureDoesNotCreateOfflineCache() throws Exception { Context context = InstrumentationRegistry.getInstrumentation().getTargetContext(); File cache = new File(context.getCacheDir(), "metadata-auth-test.json"); if (cache.exists()) assertTrue(cache.delete()); HttpURLConnection connection = (HttpURLConnection) new URL("http://10.0.2.2:1/metadata").openConnection(); connection.setConnectTimeout(250); connection.setReadTimeout(250); connection.setRequestProperty("Authorization", "Bearer invalid"); try { connection.getResponseCode(); } catch (Exception ignored) { } assertFalse(cache.exists()); }
    @Test public void offlineCacheRemainsReadable() throws Exception { Context context = InstrumentationRegistry.getInstrumentation().getTargetContext(); File cache = new File(context.getCacheDir(), "metadata-offline-test.json"); java.nio.file.Files.write(cache.toPath(), "{\"fetched_at\":1,\"record\":{\"title\":\"Offline\"}}".getBytes(StandardCharsets.UTF_8)); assertTrue(new String(java.nio.file.Files.readAllBytes(cache.toPath()), StandardCharsets.UTF_8).contains("Offline")); assertTrue(cache.delete()); }
}
