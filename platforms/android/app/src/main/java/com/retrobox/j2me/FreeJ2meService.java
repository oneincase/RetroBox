package com.retrobox.j2me;

import android.app.Service;
import android.content.Intent;
import android.os.Binder;
import android.os.IBinder;
import android.os.Parcel;
import android.os.ParcelFileDescriptor;
import android.os.Process;
import android.os.RemoteException;
import android.util.Log;
import dalvik.system.InMemoryDexClassLoader;
import java.io.ByteArrayOutputStream;
import java.io.FileDescriptor;
import java.io.InputStream;
import java.lang.reflect.Method;
import java.nio.ByteBuffer;

/**
 * Isolated `:j2me` service hosting FreeJ2ME Java MIDlet runtime over Binder-passed POSIX pipes.
 */
public final class FreeJ2meService extends Service {
    private static final String TAG = "RetroBoxJ2ME";
    static final String INTERFACE_TOKEN = "com.retrobox.j2me.IFreeJ2me";
    static final int TX_START = IBinder.FIRST_CALL_TRANSACTION;
    static final int TX_STOP = IBinder.FIRST_CALL_TRANSACTION + 1;

    private ParcelFileDescriptor inPfd;
    private ParcelFileDescriptor outPfd;
    private Thread vmThread;

    private final Binder binder = new Binder() {
        @Override
        protected boolean onTransact(int code, Parcel data, Parcel reply, int flags) throws RemoteException {
            if (code == TX_START) {
                data.enforceInterface(INTERFACE_TOKEN);
                ParcelFileDescriptor readPipe = data.readFileDescriptor();
                ParcelFileDescriptor writePipe = data.readFileDescriptor();
                String[] args = data.createStringArray();
                String dexAsset = data.readString();
                String dexCache = data.readString();
                startVm(readPipe, writePipe, args, dexAsset, dexCache);
                if (reply != null) {
                    reply.writeNoException();
                    reply.writeInt(Process.myPid());
                }
                return true;
            }
            if (code == TX_STOP) {
                data.enforceInterface(INTERFACE_TOKEN);
                stopVm();
                return true;
            }
            return super.onTransact(code, data, reply, flags);
        }
    };

    @Override
    public IBinder onBind(Intent intent) {
        return binder;
    }

    @Override
    public void onDestroy() {
        stopVm();
        super.onDestroy();
    }

    private synchronized void startVm(
            ParcelFileDescriptor readPipe,
            ParcelFileDescriptor writePipe,
            String[] args,
            String dexAsset,
            String dexCache) {
        inPfd = readPipe;
        outPfd = writePipe;
        final FileDescriptor inFd = inPfd != null ? inPfd.getFileDescriptor() : null;
        final FileDescriptor outFd = outPfd != null ? outPfd.getFileDescriptor() : null;
        final String[] vmArgs = args != null ? args : new String[0];
        final String assetPath = dexAsset != null ? dexAsset : "freej2me/freej2me-android.dex";
        final String cachePath = dexCache != null ? dexCache : getCodeCacheDir().getAbsolutePath();

        vmThread = new Thread(() -> {
            try {
                byte[] dexBytes;
                try (InputStream is = getAssets().open(assetPath)) {
                    ByteArrayOutputStream baos = new ByteArrayOutputStream();
                    byte[] buf = new byte[16384];
                    int n;
                    while ((n = is.read(buf)) > 0) {
                        baos.write(buf, 0, n);
                    }
                    dexBytes = baos.toByteArray();
                }
                InMemoryDexClassLoader loader = new InMemoryDexClassLoader(
                        ByteBuffer.wrap(dexBytes),
                        FreeJ2meService.class.getClassLoader());
                Class<?> libretro = Class.forName("org.recompile.freej2me.Libretro", true, loader);
                Method entry = libretro.getMethod(
                        "runAndroid",
                        String[].class,
                        FileDescriptor.class,
                        FileDescriptor.class,
                        String.class);
                entry.invoke(null, vmArgs, inFd, outFd, cachePath);
            } catch (Throwable t) {
                Log.e(TAG, "FreeJ2ME execution error", t);
                stopVm();
            }
        }, "retro-j2me-vm");
        vmThread.start();
    }

    private synchronized void stopVm() {
        try {
            if (inPfd != null) inPfd.close();
        } catch (Throwable ignored) {}
        try {
            if (outPfd != null) outPfd.close();
        } catch (Throwable ignored) {}
        inPfd = null;
        outPfd = null;
        Process.killProcess(Process.myPid());
    }
}
