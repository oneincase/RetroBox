package com.retrobox;
import android.app.Activity;
import android.os.Bundle;
import android.widget.TextView;
import com.retrobox.security.CredentialBridge;
public final class MainActivity extends Activity {
    public static final String SERVICE = "retrobox.metadata";
    @Override public void onCreate(Bundle state) { super.onCreate(state); TextView status = new TextView(this); status.setText("RetroBox Android host\nKeystore: ready"); status.setPadding(48,48,48,48); setContentView(status); }
    public static void migrateEnvironmentCredential(android.content.Context context, String key, String value) { if (CredentialBridge.get(context, SERVICE, key) == null && value != null && !value.isEmpty()) CredentialBridge.set(context, SERVICE, key, value); }
}
