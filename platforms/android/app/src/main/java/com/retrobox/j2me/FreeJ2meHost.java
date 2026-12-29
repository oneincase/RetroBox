package com.retrobox.j2me;

import android.app.ActivityManager;
import android.content.ComponentName;
import android.content.Context;
import android.content.Intent;
import android.content.ServiceConnection;
import android.os.IBinder;
import android.os.Looper;
import android.os.Parcel;
import android.os.ParcelFileDescriptor;
import android.os.Process;
import android.util.Log;
import java.io.File;
import java.util.Arrays;
import java.util.List;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicInteger;

/**
 * Coordinates lifecycle of the isolated `:j2me` service process from native session threads.
 */
public final class FreeJ2meHost {
    private static final String TAG = "RetroBoxJ2MEHost";
    private final Context appContext;
    private final AtomicInteger nextSession = new AtomicInteger(1);
    private int activeSessionId = 0;
    private int activeRemotePid = -1;
    private ServiceConnection activeConn = null;

    public FreeJ2meHost(Context context) {
        this.appContext = context.getApplicationContext();
    }

    public synchronized int[] spawn(String[] argv) {
        if (Looper.myLooper() == Looper.getMainLooper()) {
            Log.e(TAG, "Refusing blocking J2ME spawn on main thread");
            return null;
        }
        kill(activeSessionId);

        String[] trimmedArgs = argv != null && argv.length > 3
                ? Arrays.copyOfRange(argv, 3, argv.length)
                : (argv != null ? argv : new String[0]);

        ParcelFileDescriptor[] hostToService = null;
        ParcelFileDescriptor[] serviceToHost = null;
        final CountDownLatch connected = new CountDownLatch(1);
        final IBinder[] binderHolder = new IBinder[1];

        ServiceConnection conn = new ServiceConnection() {
            @Override
            public void onServiceConnected(ComponentName name, IBinder service) {
                binderHolder[0] = service;
                connected.countDown();
            }

            @Override
            public void onServiceDisconnected(ComponentName name) {
                connected.countDown();
            }
        };

        try {
            hostToService = ParcelFileDescriptor.createPipe();
            serviceToHost = ParcelFileDescriptor.createPipe();

            Intent intent = new Intent(appContext, FreeJ2meService.class);
            if (!appContext.bindService(intent, conn, Context.BIND_AUTO_CREATE | Context.BIND_IMPORTANT)) {
                closeQuietly(hostToService);
                closeQuietly(serviceToHost);
                return null;
            }
            if (!connected.await(8, TimeUnit.SECONDS) || binderHolder[0] == null) {
                try { appContext.unbindService(conn); } catch (Throwable ignored) {}
                closeQuietly(hostToService);
                closeQuietly(serviceToHost);
                return null;
            }

            Parcel data = Parcel.obtain();
            Parcel reply = Parcel.obtain();
            int remotePid;
            try {
                data.writeInterfaceToken(FreeJ2meService.INTERFACE_TOKEN);
                data.writeFileDescriptor(hostToService[0].getFileDescriptor());
                data.writeFileDescriptor(serviceToHost[1].getFileDescriptor());
                data.writeStringArray(trimmedArgs);
                data.writeString("freej2me/freej2me-android.dex");
                File dexCache = new File(appContext.getCodeCacheDir(), "j2me-dex");
                if (!dexCache.exists()) dexCache.mkdirs();
                data.writeString(dexCache.getAbsolutePath());
                binderHolder[0].transact(FreeJ2meService.TX_START, data, reply, 0);
                reply.readException();
                remotePid = reply.readInt();
            } finally {
                data.recycle();
                reply.recycle();
            }

            // Close service-side ends now that Binder transferred copies to `:j2me`.
            try { hostToService[0].close(); } catch (Throwable ignored) {}
            try { serviceToHost[1].close(); } catch (Throwable ignored) {}

            int readFd = serviceToHost[0].detachFd();
            int writeFd = hostToService[1].detachFd();
            int sid = nextSession.getAndIncrement();
            activeSessionId = sid;
            activeRemotePid = remotePid;
            activeConn = conn;
            return new int[] { sid, readFd, writeFd };
        } catch (Throwable t) {
            Log.e(TAG, "Failed to start FreeJ2meService", t);
            try { appContext.unbindService(conn); } catch (Throwable ignored) {}
            closeQuietly(hostToService);
            closeQuietly(serviceToHost);
            return null;
        }
    }

    public synchronized void kill(int sessionId) {
        if (activeSessionId == 0 || (sessionId > 0 && sessionId != activeSessionId)) {
            return;
        }
        ServiceConnection conn = activeConn;
        int pid = activeRemotePid;
        activeConn = null;
        activeRemotePid = -1;
        activeSessionId = 0;

        if (conn != null) {
            try {
                appContext.unbindService(conn);
            } catch (Throwable ignored) {}
        }
        if (pid > 0 && pid != Process.myPid()) {
            try {
                Process.killProcess(pid);
            } catch (Throwable ignored) {}
            waitForPidExit(pid);
        }
    }

    private void waitForPidExit(int pid) {
        ActivityManager am = appContext.getSystemService(ActivityManager.class);
        if (am == null) return;
        for (int attempt = 0; attempt < 20; attempt++) {
            boolean alive = false;
            List<ActivityManager.RunningAppProcessInfo> procs = am.getRunningAppProcesses();
            if (procs != null) {
                for (ActivityManager.RunningAppProcessInfo p : procs) {
                    if (p.pid == pid) {
                        alive = true;
                        break;
                    }
                }
            }
            if (!alive) return;
            try { Thread.sleep(15); } catch (InterruptedException e) { break; }
        }
    }

    private static void closeQuietly(ParcelFileDescriptor[] pair) {
        if (pair == null) return;
        for (ParcelFileDescriptor pfd : pair) {
            if (pfd != null) {
                try { pfd.close(); } catch (Throwable ignored) {}
            }
        }
    }
}
