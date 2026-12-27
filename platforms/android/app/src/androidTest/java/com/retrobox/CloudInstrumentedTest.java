package com.retrobox;

import android.content.Context;
import android.content.ContextWrapper;
import android.content.SharedPreferences;
import androidx.test.platform.app.InstrumentationRegistry;
import androidx.test.ext.junit.runners.AndroidJUnit4;
import java.io.*;
import java.lang.reflect.Proxy;
import java.net.*;
import java.security.Provider;
import java.security.Security;
import java.nio.charset.StandardCharsets;
import java.util.concurrent.FutureTask;
import java.util.concurrent.TimeUnit;
import org.junit.Test;
import org.junit.runner.RunWith;
import static org.junit.Assert.*;
import static org.junit.Assume.assumeTrue;

@RunWith(AndroidJUnit4.class)
public class CloudInstrumentedTest {
    static { System.loadLibrary("retrobox_android"); }
    private static native boolean check(Context context, String root, String operation, String argument);
    private final Context app = InstrumentationRegistry.getInstrumentation().getTargetContext();
    private boolean run(String op, String arg) {
        return check(app, app.getFilesDir().getPath(), op, arg);
    }

    @Test public void controlledMetadataHttp() throws Exception {
        for (boolean success : new boolean[]{false,true}) {
            try (ServerSocket listener = new ServerSocket(0, 4, InetAddress.getByName("127.0.0.1"))) {
                listener.setSoTimeout(5000);
                FutureTask<Integer> server = new FutureTask<>(() -> {
                    int count = success ? 1 : 3;
                    for (int i=0;i<count;i++) {
                        try (Socket socket=listener.accept()) {
                            socket.setSoTimeout(3000);
                            BufferedReader in=new BufferedReader(new InputStreamReader(socket.getInputStream()));
                            assertTrue(in.readLine().startsWith("GET "));
                            String line;
                            while ((line=in.readLine())!=null && !line.isEmpty()) {}
                            String body=success ? "{\"title\":\"Cached\",\"platform\":\"nes\"}" : "";
                            String response="HTTP/1.1 "+(success ? "200 OK" : "401 Unauthorized")
                                    +"\r\nContent-Length: "+body.length()+"\r\nConnection: close\r\n\r\n"+body;
                            socket.getOutputStream().write(response.getBytes(StandardCharsets.UTF_8));
                        }
                    }
                    listener.close();
                    return count;
                });
                new Thread(server, "metadata-test").start();
                boolean result=run(success ? "cache" : "401","http://127.0.0.1:"+listener.getLocalPort());
                assertEquals(success ? 1 : 3, (int)server.get(7, TimeUnit.SECONDS));
                assertTrue(result);
            }
        }
    }

    @Test public void failedPersistenceAndUnreadableKeyDoNotReplaceValue() {
        assertTrue(run("write",""));
        String name="retrobox.metadata:a5-restart";
        SharedPreferences prefs=app.getSharedPreferences("retrobox_secure_credentials",0);
        String original=prefs.getString(name,null);
        assertNotNull(original);
        assertFalse(original.contains("persist"));
        Context failed=new ContextWrapper(app) {
            @Override public Context getApplicationContext() { return this; }
            @Override public SharedPreferences getSharedPreferences(String n,int mode) {
                return (SharedPreferences) Proxy.newProxyInstance(getClassLoader(),new Class[]{SharedPreferences.class},
                    (proxy,method,args) -> {
                        if (!method.getName().equals("edit")) return method.invoke(prefs,args);
                        SharedPreferences.Editor edit=prefs.edit();
                        return Proxy.newProxyInstance(getClassLoader(),new Class[]{SharedPreferences.Editor.class},
                            (p,m,a) -> {
                                if (m.getName().equals("commit")) {edit.commit(); return false;}
                                m.invoke(edit,a); return p;
                            });
                    });
            }
        };
        try {
            assertTrue(check(failed,app.getFilesDir().getPath(),"failed-write",""));
            assertEquals(original,prefs.getString(name,null));
            // Make Keystore unavailable only in this instrumentation process.
            // Never remove the device key or rewrite a real account.
            Provider provider = Security.getProvider("AndroidKeyStore");
            assertNotNull(provider);
            int position = java.util.Arrays.asList(Security.getProviders()).indexOf(provider) + 1;
            try {
                Security.removeProvider(provider.getName());
                assertNull(Security.getProvider(provider.getName()));
                assertTrue(run("failed-read",""));
                assertTrue(run("failed-write",""));
                assertEquals(original,prefs.getString(name,null));
            } finally {
                Security.insertProviderAt(provider, position);
            }
            assertTrue(run("read",""));
            assertTrue(prefs.edit().putString(name,"invalid").commit());
            assertTrue(run("failed-read",""));
            assertTrue(run("failed-write",""));
            assertEquals("invalid",prefs.getString(name,null));
        } finally {
            assertTrue(prefs.edit().putString(name,original).commit());
            assertTrue(run("read",""));
        }
    }

    @Test public void isolatedProcess() throws Exception {
        String op=InstrumentationRegistry.getArguments().getString("isolated");
        assumeTrue(op!=null);
        String arg=InstrumentationRegistry.getArguments().getString("slot","");
        if (op.equals("join")) {
            File code=new File(app.getFilesDir(),"a5-fixture/invitation");
            try { arg=new String(java.nio.file.Files.readAllBytes(code.toPath()),StandardCharsets.UTF_8).trim(); }
            finally { assertTrue(code.delete()); }
        }
        assertTrue(op,run(op,arg));
    }
}
