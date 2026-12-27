package com.retrobox;

import android.app.NativeActivity;
import android.hardware.input.InputManager;
import android.os.Bundle;
import android.view.InputDevice;
import android.view.KeyEvent;
import android.view.MotionEvent;
import android.content.Context;
import android.content.Intent;
import android.database.Cursor;
import android.net.Uri;
import android.provider.OpenableColumns;
import java.io.InputStream;
import java.io.IOException;
import java.util.concurrent.ArrayBlockingQueue;
import android.media.AudioAttributes;
import android.media.AudioFocusRequest;
import android.media.AudioManager;
import android.view.WindowManager;
import com.retrobox.security.CredentialBridge;

public final class MainActivity extends NativeActivity implements InputManager.InputDeviceListener {
    static { System.loadLibrary("retrobox_android"); }

    // The native queue bypasses Activity dispatch. Use one event path for both
    // gameplay and Slint widgets, preserving the Android pointer/device IDs.
    private native void nativeEvent(int kind, int id, float x, float y);
    private static final int DOWN = 0, MOVE = 1, UP = 2, CANCEL = 3,
            PRESS = 4, RELEASE = 5, AXES = 6, REMOVE = 7, RESET = 8, BACK = 9;

    @Override protected void onCreate(Bundle state) {
        super.onCreate(state);
        getWindow().takeInputQueue(null);
        getSystemService(InputManager.class).registerInputDeviceListener(this, null);
    }

    @Override public void onInputDeviceAdded(int id) { onInputDeviceRemoved(id); }
    @Override public void onInputDeviceChanged(int id) { onInputDeviceRemoved(id); }
    @Override public void onInputDeviceRemoved(int id) { nativeEvent(REMOVE, id, 0, 0); }

    @Override public void onWindowFocusChanged(boolean focused) {
        if (!focused) nativeEvent(RESET, 0, 0, 0);
        super.onWindowFocusChanged(focused);
    }

    @Override protected void onPause() {
        nativeEvent(RESET, 0, 0, 0);
        super.onPause();
    }

    @Override public void onConfigurationChanged(android.content.res.Configuration config) {
        nativeEvent(RESET, 0, 0, 0);
        super.onConfigurationChanged(config);
    }

    @Override public void onBackPressed() { nativeEvent(BACK, 0, 0, 0); }

    @Override public boolean dispatchTouchEvent(MotionEvent e) {
        int index = e.getActionIndex();
        switch (e.getActionMasked()) {
            case MotionEvent.ACTION_DOWN:
            case MotionEvent.ACTION_POINTER_DOWN:
                nativeEvent(DOWN, e.getPointerId(index), e.getX(index), e.getY(index));
                break;
            case MotionEvent.ACTION_UP:
            case MotionEvent.ACTION_POINTER_UP:
                nativeEvent(UP, e.getPointerId(index), e.getX(index), e.getY(index));
                break;
            case MotionEvent.ACTION_MOVE:
                for (int i = 0; i < e.getPointerCount(); ++i)
                    nativeEvent(MOVE, e.getPointerId(i), e.getX(i), e.getY(i));
                break;
            case MotionEvent.ACTION_CANCEL:
            case MotionEvent.ACTION_OUTSIDE:
                nativeEvent(CANCEL, 0, 0, 0);
                break;
            default: return super.dispatchTouchEvent(e);
        }
        return true;
    }

    static int button(int code) {
        switch (code) {
            case KeyEvent.KEYCODE_BUTTON_B: return 1;
            case KeyEvent.KEYCODE_BUTTON_SELECT: return 4;
            case KeyEvent.KEYCODE_BUTTON_START: return 8;
            case KeyEvent.KEYCODE_DPAD_UP: return 16;
            case KeyEvent.KEYCODE_DPAD_DOWN: return 32;
            case KeyEvent.KEYCODE_DPAD_LEFT: return 64;
            case KeyEvent.KEYCODE_DPAD_RIGHT: return 128;
            case KeyEvent.KEYCODE_DPAD_CENTER:
            case KeyEvent.KEYCODE_BUTTON_A: return 256;
            case KeyEvent.KEYCODE_BUTTON_X: return 512;
            case KeyEvent.KEYCODE_BUTTON_Y: return 1024;
            case KeyEvent.KEYCODE_BUTTON_L1: return 2048;
            case KeyEvent.KEYCODE_BUTTON_R1: return 4096;
            case KeyEvent.KEYCODE_BUTTON_MODE:
            case KeyEvent.KEYCODE_MENU: return 8192;
            default: return 0;
        }
    }

    @Override public boolean dispatchKeyEvent(KeyEvent e) {
        int bit = button(e.getKeyCode());
        if (bit == 0 || e.getAction() == KeyEvent.ACTION_MULTIPLE)
            return super.dispatchKeyEvent(e);
        if (e.getRepeatCount() == 0 || e.getAction() == KeyEvent.ACTION_UP)
            nativeEvent(e.getAction() == KeyEvent.ACTION_UP ? RELEASE : PRESS, e.getDeviceId(), bit, 0);
        return true;
    }

    @Override public boolean dispatchGenericMotionEvent(MotionEvent e) {
        if (!e.isFromSource(InputDevice.SOURCE_JOYSTICK) || e.getActionMasked() != MotionEvent.ACTION_MOVE)
            return super.dispatchGenericMotionEvent(e);
        float hx = e.getAxisValue(MotionEvent.AXIS_HAT_X);
        float hy = e.getAxisValue(MotionEvent.AXIS_HAT_Y);
        nativeEvent(AXES, e.getDeviceId(), hx == 0 ? e.getX() : hx, hy == 0 ? e.getY() : hy);
        return true;
    }

    public static final String SERVICE = "retrobox.metadata";

    public void setSecureWindow(final boolean secure) {
        runOnUiThread(() -> {
            if (isFinishing() || isDestroyed()) return;
            if (secure) {
                getWindow().addFlags(WindowManager.LayoutParams.FLAG_SECURE);
            } else {
                getWindow().clearFlags(WindowManager.LayoutParams.FLAG_SECURE);
            }
        });
    }

    private static final int PICK_NES = 42;
    private final ArrayBlockingQueue<Uri> results = new ArrayBlockingQueue<>(1);
    private InputStream input;

    // Called only from the serial Rust library worker. The main looper only
    // launches the picker and forwards its result. No persisted URI grant.
    public String pickNes(boolean cover) throws Exception {
        runOnUiThread(() -> {
            if (isDestroyed() || isFinishing()) {
                results.offer(Uri.EMPTY);
                return;
            }
            try {
                startActivityForResult(new Intent(Intent.ACTION_OPEN_DOCUMENT)
                        .addCategory(Intent.CATEGORY_OPENABLE).setType(cover ? "image/*" : "*/*"), PICK_NES);
            } catch (android.content.ActivityNotFoundException unavailable) {
                results.offer(Uri.EMPTY);
            }
        });
        Uri uri = results.take();
        if (uri == Uri.EMPTY) return null;
        if (!"content".equals(uri.getScheme())) throw new IOException("Unsupported URI");
        try (Cursor cursor = getContentResolver().query(uri,
                new String[] { OpenableColumns.DISPLAY_NAME }, null, null, null)) {
            if (cursor == null || !cursor.moveToFirst() || cursor.isNull(0))
                throw new IOException("Missing display name");
            String name = cursor.getString(0);
            input = getContentResolver().openInputStream(uri);
            if (input == null) throw new IOException("No stream");
            return name;
        }
    }

    public int readNes(byte[] buffer, int length) throws IOException {
        return input.read(buffer, 0, length);
    }

    public void closeNes() throws IOException {
        InputStream stream = input;
        input = null;
        if (stream != null) stream.close();
    }

    @Override protected void onActivityResult(int code, int result, Intent data) {
        super.onActivityResult(code, result, data);
        if (code == PICK_NES) {
            Uri uri = result == RESULT_OK && data != null ? data.getData() : null;
            results.offer(uri == null ? Uri.EMPTY : uri);
        }
    }

    @Override protected void onDestroy() {
        results.offer(Uri.EMPTY);
        getSystemService(InputManager.class).unregisterInputDeviceListener(this);
        super.onDestroy();
    }

    // Only the session worker requests/releases focus. Android delivers changes
    // on the main looper, including after a headset or route transition.
    private volatile boolean hasFocus;
    private AudioFocusRequest request;

    public synchronized boolean beginGameAudio() {
        if (request != null) return hasFocus;
        request = new AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN)
                .setAudioAttributes(new AudioAttributes.Builder()
                        .setUsage(AudioAttributes.USAGE_GAME).build())
                .setOnAudioFocusChangeListener(change -> hasFocus = change == AudioManager.AUDIOFOCUS_GAIN)
                .build();
        hasFocus = getSystemService(AudioManager.class).requestAudioFocus(request)
                == AudioManager.AUDIOFOCUS_REQUEST_GRANTED;
        return hasFocus;
    }

    public boolean gameAudioActive() { return hasFocus; }

    public synchronized void endGameAudio() {
        if (request != null) {
            getSystemService(AudioManager.class).abandonAudioFocusRequest(request);
            request = null;
        }
        hasFocus = false;
    }

    public static void migrateEnvironmentCredential(Context context, String key, String value) {
        if (value != null && !value.isEmpty() && CredentialBridge.get(context, SERVICE, key) == null) {
            CredentialBridge.set(context, SERVICE, key, value);
        }
    }
}
