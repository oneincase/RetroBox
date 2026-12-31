package com.retrobox;

import android.app.NativeActivity;
import android.hardware.Sensor;
import android.hardware.SensorEvent;
import android.hardware.SensorEventListener;
import android.hardware.SensorManager;
import android.hardware.input.InputManager;
import android.os.Build;
import android.os.Bundle;
import android.os.Environment;
import android.os.VibrationEffect;
import android.os.Vibrator;
import android.os.VibratorManager;
import android.provider.DocumentsContract;
import android.provider.MediaStore;
import android.view.InputDevice;
import android.view.KeyCharacterMap;
import android.view.KeyEvent;
import android.view.MotionEvent;
import android.view.View;
import android.view.Window;
import android.view.WindowInsets;
import android.view.WindowInsetsController;
import android.view.inputmethod.InputMethodManager;
import android.graphics.Rect;
import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.ContentValues;
import android.content.Context;
import android.content.Intent;
import android.content.IntentFilter;
import android.os.BatteryManager;
import android.os.CpuHeadroomParams;
import android.os.GpuHeadroomParams;
import android.os.ParcelFileDescriptor;
import android.os.PowerManager;
import android.os.health.SystemHealthManager;
import android.content.pm.ActivityInfo;
import android.content.res.Configuration;
import android.database.Cursor;
import android.hardware.display.DisplayManager;
import android.net.Uri;
import android.os.Handler;
import android.os.Looper;
import android.os.SystemClock;
import android.provider.OpenableColumns;
import android.view.Display;
import android.view.OrientationEventListener;
import java.io.File;
import java.io.FileOutputStream;
import java.io.InputStream;
import java.io.IOException;
import java.io.OutputStream;
import android.content.res.AssetManager;
import java.util.ArrayDeque;
import java.util.ArrayList;
import java.util.concurrent.ArrayBlockingQueue;
import android.media.AudioAttributes;
import android.media.AudioFocusRequest;
import android.media.AudioManager;
import android.view.WindowManager;
import com.retrobox.security.CredentialBridge;

public final class MainActivity extends NativeActivity implements InputManager.InputDeviceListener, SensorEventListener {
    static { System.loadLibrary("retrobox_android"); }

    // The native queue bypasses Activity dispatch. Use one event path for both
    // gameplay and Slint widgets, preserving the Android pointer/device IDs.
    private native void nativeEvent(int kind, int id, float x, float y);
    private native void nativeTextKey(int action, int special, String text);
    private static final int DOWN = 0, MOVE = 1, UP = 2, CANCEL = 3,
            PRESS = 4, RELEASE = 5, AXES = 6, REMOVE = 7, RESET = 8, BACK = 9, R_AXES = 10;

    private volatile boolean gameplayImmersive = false;
    private int lastPickedFd = -1;
    private Vibrator cachedTouchVibrator;

    @SuppressWarnings("deprecation")
    private void applyImmersiveStatusBar() {
        Window window = getWindow();
        if (window == null) return;
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            WindowManager.LayoutParams lp = window.getAttributes();
            int mode = WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_ALWAYS;
            if (lp.layoutInDisplayCutoutMode != mode) {
                lp.layoutInDisplayCutoutMode = mode;
                window.setAttributes(lp);
            }
        } else if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
            WindowManager.LayoutParams lp = window.getAttributes();
            if (lp.layoutInDisplayCutoutMode != WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_SHORT_EDGES) {
                lp.layoutInDisplayCutoutMode = WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_SHORT_EDGES;
                window.setAttributes(lp);
            }
        }
        window.addFlags(WindowManager.LayoutParams.FLAG_FULLSCREEN);
        View decor = window.getDecorView();
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            window.setDecorFitsSystemWindows(false);
            WindowInsetsController controller = window.getInsetsController();
            if (controller != null) {
                if (gameplayImmersive) {
                    controller.hide(WindowInsets.Type.statusBars() | WindowInsets.Type.navigationBars());
                } else {
                    controller.hide(WindowInsets.Type.statusBars());
                    controller.show(WindowInsets.Type.navigationBars());
                }
                controller.setSystemBarsBehavior(
                        WindowInsetsController.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE);
            }
        } else {
            int flags = View.SYSTEM_UI_FLAG_LAYOUT_STABLE
                    | View.SYSTEM_UI_FLAG_LAYOUT_FULLSCREEN
                    | View.SYSTEM_UI_FLAG_FULLSCREEN
                    | View.SYSTEM_UI_FLAG_IMMERSIVE_STICKY;
            if (gameplayImmersive) {
                flags |= View.SYSTEM_UI_FLAG_LAYOUT_HIDE_NAVIGATION
                        | View.SYSTEM_UI_FLAG_HIDE_NAVIGATION;
            }
            decor.setSystemUiVisibility(flags);
        }
    }

    public void setGameplayImmersive(boolean enabled) {
        gameplayImmersive = enabled;
        runOnUiThread(() -> {
            if (isDestroyed() || isFinishing()) return;
            applyImmersiveStatusBar();
            View decor = getWindow() != null ? getWindow().getDecorView() : null;
            if (decor != null) {
                if (!enabled && Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                    decor.setSystemGestureExclusionRects(java.util.Collections.emptyList());
                }
                decor.requestApplyInsets();
            }
        });
    }

    public void setSystemGestureExclusions(int[] xywh) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.Q) return;
        final int[] copy = xywh != null ? xywh.clone() : new int[0];
        runOnUiThread(() -> {
            if (isDestroyed() || isFinishing()) return;
            Window window = getWindow();
            View decor = window != null ? window.getDecorView() : null;
            if (decor == null) return;
            if (copy.length < 4 || !gameplayImmersive) {
                decor.setSystemGestureExclusionRects(java.util.Collections.emptyList());
                return;
            }
            int maxW = Math.max(1, decor.getWidth());
            int maxH = Math.max(1, decor.getHeight());
            ArrayList<Rect> rects = new ArrayList<>();
            for (int i = 0; i + 3 < copy.length; i += 4) {
                int l = Math.max(0, Math.min(maxW, copy[i]));
                int t = Math.max(0, Math.min(maxH, copy[i + 1]));
                int r = Math.max(l, Math.min(maxW, copy[i] + copy[i + 2]));
                int b = Math.max(t, Math.min(maxH, copy[i + 1] + copy[i + 3]));
                if (r > l && b > t) {
                    rects.add(new Rect(l, t, r, b));
                }
            }
            decor.setSystemGestureExclusionRects(rects);
        });
    }

    @SuppressWarnings("deprecation")
    private Vibrator getTouchVibrator() {
        Vibrator v = cachedTouchVibrator;
        if (v != null) return v;
        try {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                VibratorManager vm = (VibratorManager) getSystemService(Context.VIBRATOR_MANAGER_SERVICE);
                if (vm != null) v = vm.getDefaultVibrator();
            } else {
                v = (Vibrator) getSystemService(Context.VIBRATOR_SERVICE);
            }
            if (v != null && !v.hasVibrator()) v = null;
        } catch (Throwable ignored) {
            v = null;
        }
        cachedTouchVibrator = v;
        return v;
    }

    @SuppressWarnings("deprecation")
    public void triggerTouchHaptic(int level, int kind) {
        if (level <= 0) return;
        try {
            Vibrator v = getTouchVibrator();
            if (v == null) return;
            boolean strong = kind > 0;
            int ms = level >= 2 ? (strong ? 18 : 13) : (strong ? 12 : 8);
            int amp = level >= 2 ? (strong ? 190 : 140) : (strong ? 120 : 75);
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                v.vibrate(VibrationEffect.createOneShot(ms, amp));
            } else {
                v.vibrate(ms);
            }
        } catch (Throwable ignored) {}
    }

    public void showSoftInput(boolean show) {
        runOnUiThread(() -> {
            if (isDestroyed() || isFinishing()) return;
            try {
                InputMethodManager imm = (InputMethodManager) getSystemService(Context.INPUT_METHOD_SERVICE);
                View decor = getWindow() != null ? getWindow().getDecorView() : null;
                if (imm == null || decor == null) return;
                if (show) {
                    decor.requestFocus();
                    imm.showSoftInput(decor, InputMethodManager.SHOW_IMPLICIT);
                } else {
                    imm.hideSoftInputFromWindow(decor.getWindowToken(), 0);
                }
            } catch (Throwable ignored) {}
        });
    }

    private final OrientationLockHelper orientationLock = new OrientationLockHelper();
    private final Handler orientationHandler = new Handler(Looper.getMainLooper());
    private OrientationEventListener orientationEventListener;
    private DisplayManager displayManager;
    private boolean activityResumed = false;
    private int lastDisplayRotation = -1;

    private final Runnable orientationFlipTask = () -> {
        if (isDestroyed() || isFinishing() || !activityResumed) return;
        handleOrientationEvaluation(orientationLock.onDwellElapsed(
                SystemClock.uptimeMillis(),
                isDisplayPortrait(),
                getCurrentDisplayRotation()));
    };

    private final DisplayManager.DisplayListener displayListener = new DisplayManager.DisplayListener() {
        @Override public void onDisplayAdded(int displayId) {}
        @Override public void onDisplayRemoved(int displayId) {}
        @Override public void onDisplayChanged(int displayId) {
            if (displayId != Display.DEFAULT_DISPLAY || isDestroyed() || isFinishing()) return;
            int rotation = getCurrentDisplayRotation();
            if (rotation >= 0 && rotation != lastDisplayRotation) {
                lastDisplayRotation = rotation;
                nativeEvent(RESET, 0, 0, 0);
                applyImmersiveStatusBar();
                View decor = getWindow() != null ? getWindow().getDecorView() : null;
                if (decor != null) {
                    decor.requestApplyInsets();
                }
                handleOrientationEvaluation(orientationLock.reevaluate(
                        SystemClock.uptimeMillis(),
                        isDisplayPortrait(),
                        rotation));
            }
        }
    };

    @SuppressWarnings("deprecation")
    private int getCurrentDisplayRotation() {
        try {
            Display display = Build.VERSION.SDK_INT >= Build.VERSION_CODES.R
                    ? getDisplay()
                    : getWindowManager().getDefaultDisplay();
            if (display != null) {
                return display.getRotation();
            }
        } catch (Throwable ignored) {}
        return -1;
    }

    private boolean isDisplayPortrait() {
        Configuration cfg = getResources().getConfiguration();
        return cfg != null && cfg.orientation == Configuration.ORIENTATION_PORTRAIT;
    }

    private void handleOrientationEvaluation(OrientationLockHelper.Evaluation eval) {
        switch (eval.action) {
            case SCHEDULE:
                orientationHandler.removeCallbacks(orientationFlipTask);
                orientationHandler.postDelayed(orientationFlipTask, eval.delayMs);
                break;
            case CANCEL:
                orientationHandler.removeCallbacks(orientationFlipTask);
                break;
            case COMMIT:
                orientationHandler.removeCallbacks(orientationFlipTask);
                if (getRequestedOrientation() != eval.requestedOrientation) {
                    setRequestedOrientation(eval.requestedOrientation);
                    applyImmersiveStatusBar();
                }
                break;
            case NONE:
            default:
                break;
        }
    }

    private void syncOrientationListener() {
        if (orientationEventListener == null) return;
        boolean wantListener = activityResumed
                && !orientationLock.isLandscapeLocked()
                && orientationEventListener.canDetectOrientation();
        if (wantListener) {
            orientationEventListener.enable();
        } else {
            orientationHandler.removeCallbacks(orientationFlipTask);
            orientationEventListener.disable();
            orientationLock.onSensorDisabled();
        }
    }

    @Override protected void onCreate(Bundle state) {
        super.onCreate(state);
        applyImmersiveStatusBar();
        getWindow().getDecorView().post(this::applyImmersiveStatusBar);
        getWindow().takeInputQueue(null);
        getSystemService(InputManager.class).registerInputDeviceListener(this, null);
        lastDisplayRotation = getCurrentDisplayRotation();
        displayManager = getSystemService(DisplayManager.class);
        if (displayManager != null) {
            displayManager.registerDisplayListener(displayListener, orientationHandler);
        }
        orientationEventListener = new OrientationEventListener(this, SensorManager.SENSOR_DELAY_UI) {
            @Override public void onOrientationChanged(int orientation) {
                if (isDestroyed() || isFinishing() || !activityResumed) return;
                handleOrientationEvaluation(orientationLock.onSensorAngle(
                        orientation,
                        SystemClock.uptimeMillis(),
                        isDisplayPortrait(),
                        getCurrentDisplayRotation()));
            }
        };
    }

    private volatile boolean motionWanted = false;
    private final float[] motionState = new float[] { 0f, 9.81f, 0f, 0f, 0f, 0f };

    private void syncSensorRegistration(boolean enable) {
        try {
            SensorManager sm = (SensorManager) getSystemService(Context.SENSOR_SERVICE);
            if (sm == null) return;
            sm.unregisterListener(this);
            if (enable && motionWanted) {
                Sensor accel = sm.getDefaultSensor(Sensor.TYPE_ACCELEROMETER);
                Sensor gyro = sm.getDefaultSensor(Sensor.TYPE_GYROSCOPE);
                if (accel != null) sm.registerListener(this, accel, SensorManager.SENSOR_DELAY_GAME);
                if (gyro != null) sm.registerListener(this, gyro, SensorManager.SENSOR_DELAY_GAME);
            }
        } catch (Throwable ignored) {}
    }

    public void setMotionEnabled(boolean enabled) {
        motionWanted = enabled;
        runOnUiThread(() -> {
            if (!isDestroyed() && !isFinishing()) {
                syncSensorRegistration(enabled);
            }
        });
    }

    public float[] pollMotion() {
        synchronized (motionState) {
            return motionState.clone();
        }
    }

    @Override public void onSensorChanged(SensorEvent event) {
        if (event == null || event.values == null || event.values.length < 3) return;
        synchronized (motionState) {
            if (event.sensor.getType() == Sensor.TYPE_ACCELEROMETER) {
                motionState[0] = event.values[0];
                motionState[1] = event.values[1];
                motionState[2] = event.values[2];
            } else if (event.sensor.getType() == Sensor.TYPE_GYROSCOPE) {
                motionState[3] = event.values[0];
                motionState[4] = event.values[1];
                motionState[5] = event.values[2];
            }
        }
    }

    @Override public void onAccuracyChanged(Sensor sensor, int accuracy) {}

    public String[] listGamepads() {
        ArrayList<String> list = new ArrayList<>();
        try {
            for (int id : InputDevice.getDeviceIds()) {
                InputDevice dev = InputDevice.getDevice(id);
                if (dev == null || dev.isVirtual()) continue;
                int src = dev.getSources();
                boolean isPad = (src & InputDevice.SOURCE_GAMEPAD) == InputDevice.SOURCE_GAMEPAD
                        || (src & InputDevice.SOURCE_JOYSTICK) == InputDevice.SOURCE_JOYSTICK;
                if (!isPad) continue;
                String name = dev.getName();
                if (name == null || name.isEmpty()) name = "Gamepad #" + id;
                list.add(id + "\t" + name.replace('\t', ' ').replace('\n', ' '));
            }
        } catch (Throwable ignored) {}
        return list.toArray(new String[0]);
    }

    @SuppressWarnings("deprecation")
    public void setRumble(int deviceId, int strong, int weak) {
        try {
            int peak = Math.max(Math.max(0, strong), Math.max(0, weak));
            int avg = (Math.max(strong, weak) * 2 + Math.min(strong, weak)) / 3;
            int amp = peak <= 0 ? 0 : Math.max(24, Math.min(255, (avg * 255) / 65535));
            Vibrator target = null;
            if (deviceId > 0) {
                InputDevice dev = InputDevice.getDevice(deviceId);
                if (dev != null) {
                    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                        VibratorManager vm = dev.getVibratorManager();
                        if (vm != null && vm.getVibratorIds().length > 0) {
                            target = vm.getDefaultVibrator();
                        }
                    } else {
                        Vibrator dv = dev.getVibrator();
                        if (dv != null && dv.hasVibrator()) target = dv;
                    }
                }
            }
            if (target == null) {
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                    VibratorManager vm = (VibratorManager) getSystemService(Context.VIBRATOR_MANAGER_SERVICE);
                    if (vm != null) target = vm.getDefaultVibrator();
                } else {
                    target = (Vibrator) getSystemService(Context.VIBRATOR_SERVICE);
                }
            }
            if (target == null || !target.hasVibrator()) return;
            if (amp == 0) {
                target.cancel();
            } else if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                target.vibrate(VibrationEffect.createOneShot(180, amp));
            } else {
                target.vibrate(180);
            }
        } catch (Throwable ignored) {}
    }

    @Override protected void onResume() {
        super.onResume();
        activityResumed = true;
        applyImmersiveStatusBar();
        syncSensorRegistration(motionWanted);
        syncOrientationListener();
    }

    public boolean hasHardwareGamepad() {
        try {
            for (int id : InputDevice.getDeviceIds()) {
                InputDevice dev = InputDevice.getDevice(id);
                if (dev == null || dev.isVirtual()) continue;
                int src = dev.getSources();
                boolean isPad = (src & InputDevice.SOURCE_GAMEPAD) == InputDevice.SOURCE_GAMEPAD
                        || (src & InputDevice.SOURCE_JOYSTICK) == InputDevice.SOURCE_JOYSTICK;
                if (isPad) return true;
            }
        } catch (Throwable ignored) {}
        return false;
    }

    @Override public void onInputDeviceAdded(int id) { onInputDeviceRemoved(id); }
    @Override public void onInputDeviceChanged(int id) { onInputDeviceRemoved(id); }
    @Override public void onInputDeviceRemoved(int id) { nativeEvent(REMOVE, id, hasHardwareGamepad() ? 1.0f : 0.0f, 0); }

    @Override public void onWindowFocusChanged(boolean focused) {
        if (focused) {
            applyImmersiveStatusBar();
        } else {
            nativeEvent(RESET, 0, 0, 0);
        }
        super.onWindowFocusChanged(focused);
    }

    @Override protected void onPause() {
        activityResumed = false;
        syncOrientationListener();
        syncSensorRegistration(false);
        nativeEvent(RESET, 0, 0, 0);
        super.onPause();
    }

    @Override public void onConfigurationChanged(android.content.res.Configuration config) {
        nativeEvent(RESET, 0, 0, 0);
        super.onConfigurationChanged(config);
        applyImmersiveStatusBar();
        lastDisplayRotation = getCurrentDisplayRotation();
        handleOrientationEvaluation(orientationLock.reevaluate(
                SystemClock.uptimeMillis(),
                config.orientation == Configuration.ORIENTATION_PORTRAIT,
                lastDisplayRotation));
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
            case KeyEvent.KEYCODE_BUTTON_L2: return 16384;
            case KeyEvent.KEYCODE_BUTTON_R2: return 32768;
            case KeyEvent.KEYCODE_BUTTON_THUMBL: return 65536;
            case KeyEvent.KEYCODE_BUTTON_THUMBR: return 131072;
            case KeyEvent.KEYCODE_BUTTON_MODE:
            case KeyEvent.KEYCODE_MENU: return 8192;
            default: return 0;
        }
    }

    static int specialKey(int code) {
        switch (code) {
            case KeyEvent.KEYCODE_DEL: return 1;
            case KeyEvent.KEYCODE_FORWARD_DEL: return 2;
            case KeyEvent.KEYCODE_ENTER:
            case KeyEvent.KEYCODE_NUMPAD_ENTER: return 3;
            case KeyEvent.KEYCODE_TAB: return 4;
            case KeyEvent.KEYCODE_ESCAPE: return 5;
            case KeyEvent.KEYCODE_MOVE_HOME: return 6;
            case KeyEvent.KEYCODE_MOVE_END: return 7;
            default: return 0;
        }
    }

    @Override public boolean dispatchKeyEvent(KeyEvent e) {
        int bit = button(e.getKeyCode());
        if (bit != 0 && e.getAction() != KeyEvent.ACTION_MULTIPLE) {
            if (e.getRepeatCount() == 0 || e.getAction() == KeyEvent.ACTION_UP)
                nativeEvent(e.getAction() == KeyEvent.ACTION_UP ? RELEASE : PRESS, e.getDeviceId(), bit, 0);
            return true;
        }
        int action = e.getAction();
        if (action == KeyEvent.ACTION_MULTIPLE) {
            String chars = e.getCharacters();
            if (chars != null && !chars.isEmpty()) {
                nativeTextKey(3, 0, chars);
                return true;
            }
            return super.dispatchKeyEvent(e);
        }
        if (action == KeyEvent.ACTION_DOWN || action == KeyEvent.ACTION_UP) {
            int special = specialKey(e.getKeyCode());
            int evAction = action == KeyEvent.ACTION_UP ? 2 : (e.getRepeatCount() > 0 ? 1 : 0);
            if (special != 0) {
                nativeTextKey(evAction, special, "");
                return true;
            }
            int ch = e.getUnicodeChar();
            if (ch > 0 && (ch & KeyCharacterMap.COMBINING_ACCENT) == 0 && !Character.isISOControl(ch)) {
                nativeTextKey(evAction, 0, new String(Character.toChars(ch)));
                return true;
            }
        }
        return super.dispatchKeyEvent(e);
    }

    @Override public boolean dispatchGenericMotionEvent(MotionEvent e) {
        if (!e.isFromSource(InputDevice.SOURCE_JOYSTICK) || e.getActionMasked() != MotionEvent.ACTION_MOVE)
            return super.dispatchGenericMotionEvent(e);
        float hx = e.getAxisValue(MotionEvent.AXIS_HAT_X);
        float hy = e.getAxisValue(MotionEvent.AXIS_HAT_Y);
        nativeEvent(AXES, e.getDeviceId(), hx == 0 ? e.getX() : hx, hy == 0 ? e.getY() : hy);
        float rzX = e.getAxisValue(MotionEvent.AXIS_Z);
        float rzY = e.getAxisValue(MotionEvent.AXIS_RZ);
        if (rzX != 0f || rzY != 0f) {
            nativeEvent(R_AXES, e.getDeviceId(), rzX, rzY);
        }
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
    private static final int PICK_TREE = 43;
    private static final int SCAN_QR = 44;
    private final ArrayBlockingQueue<Uri> results = new ArrayBlockingQueue<>(1);
    private final ArrayBlockingQueue<String> qrResults = new ArrayBlockingQueue<>(1);
    private android.net.wifi.WifiManager.MulticastLock multicastLock;
    private InputStream input;

    public synchronized void setMulticastLock(boolean enabled) {
        try {
            if (enabled) {
                if (multicastLock == null) {
                    android.net.wifi.WifiManager wm =
                            (android.net.wifi.WifiManager) getApplicationContext()
                                    .getSystemService(Context.WIFI_SERVICE);
                    if (wm != null) {
                        multicastLock = wm.createMulticastLock("retrobox-mdns");
                        multicastLock.setReferenceCounted(false);
                    }
                }
                if (multicastLock != null && !multicastLock.isHeld()) {
                    multicastLock.acquire();
                }
            } else if (multicastLock != null && multicastLock.isHeld()) {
                multicastLock.release();
            }
        } catch (Throwable ignored) {}
    }

    public String scanQrCode(boolean isEnglish) throws Exception {
        qrResults.clear();
        runOnUiThread(() -> {
            if (isDestroyed() || isFinishing()) {
                qrResults.offer("");
                return;
            }
            try {
                Intent intent = new Intent(this, QrScannerActivity.class);
                intent.putExtra(QrScannerActivity.EXTRA_IS_ENGLISH, isEnglish);
                startActivityForResult(intent, SCAN_QR);
            } catch (Throwable unavailable) {
                qrResults.offer("");
            }
        });
        String decoded = qrResults.take();
        return decoded == null || decoded.isEmpty() ? null : decoded;
    }

    // Called only from the serial Rust library worker. The main looper only
    // launches the picker and forwards its result. No persisted URI grant.
    public String pickNes(boolean cover) throws Exception {
        results.clear();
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
            closeNes();
            try {
                ParcelFileDescriptor pfd = getContentResolver().openFileDescriptor(uri, "r");
                if (pfd != null) {
                    lastPickedFd = pfd.detachFd();
                    return name;
                }
            } catch (Throwable ignored) {}
            input = getContentResolver().openInputStream(uri);
            if (input == null) throw new IOException("No stream");
            return name;
        }
    }

    public int takePickedFd() {
        int fd = lastPickedFd;
        lastPickedFd = -1;
        return fd;
    }

    public int detachReadableFd(String uriStr) {
        if (uriStr == null || uriStr.isEmpty()) return -1;
        try {
            ParcelFileDescriptor pfd = getContentResolver().openFileDescriptor(Uri.parse(uriStr), "r");
            return pfd != null ? pfd.detachFd() : -1;
        } catch (Throwable ignored) {
            return -1;
        }
    }

    public String pickTree() throws Exception {
        results.clear();
        runOnUiThread(() -> {
            if (isDestroyed() || isFinishing()) {
                results.offer(Uri.EMPTY);
                return;
            }
            try {
                startActivityForResult(new Intent(Intent.ACTION_OPEN_DOCUMENT_TREE), PICK_TREE);
            } catch (android.content.ActivityNotFoundException unavailable) {
                results.offer(Uri.EMPTY);
            }
        });
        Uri uri = results.take();
        if (uri == Uri.EMPTY) return null;
        if (!"content".equals(uri.getScheme())) throw new IOException("Unsupported URI");
        return uri.toString();
    }

    public String[] listTreeFiles(String treeUriStr) throws IOException {
        Uri treeUri = Uri.parse(treeUriStr);
        String rootDocId = DocumentsContract.getTreeDocumentId(treeUri);
        ArrayList<String> files = new ArrayList<>();
        ArrayDeque<String[]> queue = new ArrayDeque<>();
        queue.add(new String[] { rootDocId, "", "0" });
        final String[] cols = new String[] {
                DocumentsContract.Document.COLUMN_DOCUMENT_ID,
                DocumentsContract.Document.COLUMN_DISPLAY_NAME,
                DocumentsContract.Document.COLUMN_MIME_TYPE
        };
        while (!queue.isEmpty() && files.size() < 5000) {
            String[] cur = queue.poll();
            String docId = cur[0];
            String relDir = cur[1];
            int depth = Integer.parseInt(cur[2]);
            Uri childrenUri = DocumentsContract.buildChildDocumentsUriUsingTree(treeUri, docId);
            try (Cursor cursor = getContentResolver().query(childrenUri, cols, null, null, null)) {
                if (cursor == null) continue;
                while (cursor.moveToNext() && files.size() < 5000) {
                    String childId = cursor.getString(0);
                    String name = cursor.getString(1);
                    String mime = cursor.getString(2);
                    if (childId == null || name == null || name.startsWith(".")) continue;
                    String safeName = name.replace('\t', ' ').replace('\n', ' ');
                    if (DocumentsContract.Document.MIME_TYPE_DIR.equals(mime)) {
                        if (depth < 6) {
                            String nextRel = relDir.isEmpty() ? safeName : (relDir + "/" + safeName);
                            queue.add(new String[] { childId, nextRel, Integer.toString(depth + 1) });
                        }
                    } else {
                        Uri docUri = DocumentsContract.buildDocumentUriUsingTree(treeUri, childId);
                        files.add(relDir + "\t" + safeName + "\t" + docUri.toString());
                    }
                }
            }
        }
        return files.toArray(new String[0]);
    }

    public void openTreeDocument(String docUriStr) throws IOException {
        closeNes();
        input = getContentResolver().openInputStream(Uri.parse(docUriStr));
        if (input == null) throw new IOException("No stream");
    }

    public String saveScreenshot(String fileName, byte[] pngBytes) throws IOException {
        if (Build.VERSION.SDK_INT >= 29) {
            ContentValues values = new ContentValues();
            values.put(MediaStore.Images.Media.DISPLAY_NAME, fileName);
            values.put(MediaStore.Images.Media.MIME_TYPE, "image/png");
            values.put(MediaStore.Images.Media.RELATIVE_PATH, Environment.DIRECTORY_PICTURES + "/RetroBox");
            values.put(MediaStore.Images.Media.IS_PENDING, 1);
            Uri uri = getContentResolver().insert(MediaStore.Images.Media.EXTERNAL_CONTENT_URI, values);
            if (uri == null) throw new IOException("MediaStore insert failed");
            try (OutputStream out = getContentResolver().openOutputStream(uri)) {
                if (out == null) throw new IOException("Screenshot stream failed");
                out.write(pngBytes);
            }
            values.clear();
            values.put(MediaStore.Images.Media.IS_PENDING, 0);
            getContentResolver().update(uri, values, null, null);
            return "Pictures/RetroBox/" + fileName;
        }
        File dir = getExternalFilesDir(Environment.DIRECTORY_PICTURES);
        if (dir == null) dir = new File(getFilesDir(), "screenshots");
        if (!dir.exists() && !dir.mkdirs()) throw new IOException("mkdir failed");
        File outFile = new File(dir, fileName);
        try (FileOutputStream out = new FileOutputStream(outFile)) {
            out.write(pngBytes);
            out.getFD().sync();
        }
        return outFile.getAbsolutePath();
    }

    public String saveTrace(String fileName, byte[] traceBytes) throws IOException {
        if (Build.VERSION.SDK_INT >= 29) {
            ContentValues values = new ContentValues();
            values.put(MediaStore.Downloads.DISPLAY_NAME, fileName);
            values.put(MediaStore.Downloads.MIME_TYPE, "application/octet-stream");
            values.put(MediaStore.Downloads.RELATIVE_PATH, Environment.DIRECTORY_DOWNLOADS + "/RetroBox");
            values.put(MediaStore.Downloads.IS_PENDING, 1);
            Uri uri = getContentResolver().insert(MediaStore.Downloads.EXTERNAL_CONTENT_URI, values);
            if (uri == null) throw new IOException("MediaStore trace insert failed");
            try (OutputStream out = getContentResolver().openOutputStream(uri)) {
                if (out == null) throw new IOException("Trace stream failed");
                out.write(traceBytes);
            }
            values.clear();
            values.put(MediaStore.Downloads.IS_PENDING, 0);
            getContentResolver().update(uri, values, null, null);
            return "Download/RetroBox/" + fileName;
        }
        File dir = getExternalFilesDir("netplay-traces");
        if (dir == null) dir = new File(getFilesDir(), "netplay-traces");
        if (!dir.exists() && !dir.mkdirs()) throw new IOException("mkdir failed");
        File outFile = new File(dir, fileName);
        try (FileOutputStream out = new FileOutputStream(outFile)) {
            out.write(traceBytes);
            out.getFD().sync();
        }
        return outFile.getAbsolutePath();
    }

    public int readNes(byte[] buffer, int length) throws IOException {
        return input.read(buffer, 0, length);
    }

    public void closeNes() throws IOException {
        int fd = lastPickedFd;
        lastPickedFd = -1;
        if (fd >= 0) {
            try {
                ParcelFileDescriptor.adoptFd(fd).close();
            } catch (Throwable ignored) {}
        }
        InputStream stream = input;
        input = null;
        if (stream != null) stream.close();
    }

    @Override protected void onActivityResult(int code, int result, Intent data) {
        super.onActivityResult(code, result, data);
        if (code == PICK_NES || code == PICK_TREE) {
            Uri uri = result == RESULT_OK && data != null ? data.getData() : null;
            results.offer(uri == null ? Uri.EMPTY : uri);
        } else if (code == SCAN_QR) {
            String payload = result == RESULT_OK && data != null
                    ? data.getStringExtra(QrScannerActivity.EXTRA_QR_PAYLOAD)
                    : null;
            qrResults.offer(payload == null ? "" : payload);
        }
    }

    @Override protected void onDestroy() {
        activityResumed = false;
        setMulticastLock(false);
        orientationHandler.removeCallbacks(orientationFlipTask);
        if (orientationEventListener != null) {
            orientationEventListener.disable();
        }
        if (displayManager != null) {
            displayManager.unregisterDisplayListener(displayListener);
        }
        results.offer(Uri.EMPTY);
        qrResults.offer("");
        getSystemService(InputManager.class).unregisterInputDeviceListener(this);
        super.onDestroy();
        if (j2meHost != null) {
            j2meHost.kill(-1);
        }
    }

    private com.retrobox.j2me.FreeJ2meHost j2meHost;

    private synchronized com.retrobox.j2me.FreeJ2meHost ensureJ2meHost() {
        if (j2meHost == null) {
            j2meHost = new com.retrobox.j2me.FreeJ2meHost(this);
        }
        return j2meHost;
    }

    public int[] spawnJ2meProcess(String[] argv) {
        return ensureJ2meHost().spawn(argv);
    }

    public void killJ2meProcess(int sessionId) {
        if (j2meHost != null) {
            j2meHost.kill(sessionId);
        }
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

    // Unpack bundled open PPSSPP assets (fonts, flash0, shaders) lazily onto private storage.
    // Must only be called from the background retro-session worker thread.
    public void copyPpssppAssets(String destDir) throws IOException {
        File dir = new File(destDir);
        File sentinel = new File(dir, "ppge_atlas.zim");
        if (sentinel.isFile()) {
            return;
        }
        copyAssetTreeWithSentinel(getAssets(), "PPSSPP/assets", dir, "ppge_atlas.zim");
    }

    // Seed bundled open-source NDS freebios (bios7.bin / bios9.bin) lazily into system dir.
    // Must only be called from the background retro-session worker thread.
    public void copyFreebiosAssets(String destDir) throws IOException {
        File dir = new File(destDir);
        if (new File(dir, "bios7.bin").isFile() && new File(dir, "bios9.bin").isFile()) {
            return;
        }
        copyAssetTreeWithSentinel(getAssets(), "freebios", dir, "bios9.bin");
    }

    // Seed bundled Dolphin GameCube Sys assets (shaders, GameSettings, fonts) lazily into system dir.
    // Must only be called from the background retro-session worker thread.
    public void copyDolphinAssets(String destDir) throws IOException {
        File dir = new File(destDir);
        File sentinel = new File(dir, "totaldb.dsy");
        if (sentinel.isFile()) {
            return;
        }
        copyAssetTreeWithSentinel(getAssets(), "dolphin-emu/Sys", dir, "totaldb.dsy");
    }

    private final java.util.Map<android.view.Surface, android.graphics.SurfaceTexture> offscreenVulkanSurfaces =
        new java.util.IdentityHashMap<>();

    // Offscreen Surface backed by a detached SurfaceTexture for Vulkan surface negotiation (e.g. Dolphin).
    public android.view.Surface createOffscreenVulkanSurface(int width, int height) {
        android.graphics.SurfaceTexture st = new android.graphics.SurfaceTexture(false);
        st.setDefaultBufferSize(Math.max(1, width), Math.max(1, height));
        android.view.Surface surface = new android.view.Surface(st);
        synchronized (offscreenVulkanSurfaces) {
            offscreenVulkanSurfaces.put(surface, st);
        }
        return surface;
    }

    public void releaseOffscreenVulkanSurface(android.view.Surface surface) {
        if (surface == null) {
            return;
        }
        android.graphics.SurfaceTexture st;
        synchronized (offscreenVulkanSurfaces) {
            st = offscreenVulkanSurfaces.remove(surface);
        }
        try {
            surface.release();
        } catch (Throwable ignored) {}
        if (st != null) {
            try {
                st.release();
            } catch (Throwable ignored) {}
        }
    }

    public boolean copyToClipboard(String text) {
        if (text == null) return false;
        runOnUiThread(() -> {
            try {
                ClipboardManager cm = (ClipboardManager) getSystemService(Context.CLIPBOARD_SERVICE);
                if (cm != null) {
                    cm.setPrimaryClip(ClipData.newPlainText("RetroBox", text));
                }
            } catch (Throwable ignored) {}
        });
        return true;
    }

    public String pasteFromClipboard() {
        try {
            final String[] holder = new String[1];
            final java.util.concurrent.CountDownLatch latch = new java.util.concurrent.CountDownLatch(1);
            runOnUiThread(() -> {
                try {
                    ClipboardManager cm = (ClipboardManager) getSystemService(Context.CLIPBOARD_SERVICE);
                    if (cm != null && cm.hasPrimaryClip()) {
                        ClipData clip = cm.getPrimaryClip();
                        if (clip != null && clip.getItemCount() > 0) {
                            CharSequence cs = clip.getItemAt(0).coerceToText(this);
                            if (cs != null) holder[0] = cs.toString();
                        }
                    }
                } catch (Throwable ignored) {}
                latch.countDown();
            });
            latch.await(500, java.util.concurrent.TimeUnit.MILLISECONDS);
            return holder[0] == null ? "" : holder[0];
        } catch (Throwable ignored) {
            return "";
        }
    }

    private static void copyAssetFile(AssetManager assets, String assetPath, File target, boolean sync) throws IOException {
        File parent = target.getParentFile();
        if (parent != null && !parent.exists() && !parent.mkdirs()) {
            throw new IOException("mkdir failed: " + parent);
        }
        try (InputStream in = assets.open(assetPath);
             FileOutputStream out = new FileOutputStream(target)) {
            byte[] buf = new byte[16384];
            int n;
            while ((n = in.read(buf)) > 0) {
                out.write(buf, 0, n);
            }
            if (sync) {
                out.getFD().sync();
            }
        }
    }

    private static void copyAssetTreeWithSentinel(AssetManager assets, String assetRoot, File dir, String sentinelName) throws IOException {
        copyAssetTree(assets, assetRoot, dir, sentinelName);
        File sentinel = new File(dir, sentinelName);
        File tmp = new File(dir, sentinelName + ".tmp");
        if (tmp.exists()) {
            tmp.delete();
        }
        copyAssetFile(assets, assetRoot + "/" + sentinelName, tmp, true);
        if (sentinel.exists() && !sentinel.delete()) {
            throw new IOException("replace failed: " + sentinel);
        }
        if (!tmp.renameTo(sentinel)) {
            throw new IOException("rename failed: " + tmp + " -> " + sentinel);
        }
    }

    private static void copyAssetTree(AssetManager assets, String assetPath, File target, String deferRootFile) throws IOException {
        String[] children = assets.list(assetPath);
        if (children == null || children.length == 0) {
            if (deferRootFile != null && target.getName().equals(deferRootFile)) {
                return;
            }
            if (target.isFile()) {
                return;
            }
            copyAssetFile(assets, assetPath, target, false);
            return;
        }
        if (!target.exists() && !target.mkdirs()) {
            throw new IOException("mkdir failed: " + target);
        }
        for (String child : children) {
            String nextDefer = (deferRootFile != null && child.equals(deferRootFile)) ? deferRootFile : null;
            copyAssetTree(assets, assetPath + "/" + child, new File(target, child), nextDefer);
        }
    }

    public void setLandscapeLocked(boolean landscape) {
        runOnUiThread(() -> {
            if (isDestroyed() || isFinishing()) return;
            orientationHandler.removeCallbacks(orientationFlipTask);
            boolean canDetect = orientationEventListener != null
                    && orientationEventListener.canDetectOrientation();
            int requested = orientationLock.setLandscapeLocked(landscape, canDetect);
            if (getRequestedOrientation() != requested) {
                setRequestedOrientation(requested);
            }
            syncOrientationListener();
            applyImmersiveStatusBar();
        });
    }

    public static void migrateEnvironmentCredential(Context context, String key, String value) {
        if (value != null && !value.isEmpty() && CredentialBridge.get(context, SERVICE, key) == null) {
            CredentialBridge.set(context, SERVICE, key, value);
        }
    }

    private long lastCpuHeadroomMs = 0L;
    private long cachedCpuHeadroomBusyMilliPct = -1L;
    private long lastGpuHeadroomMs = 0L;
    private long cachedGpuHeadroomBusyMilliPct = -1L;
    private int batteryChargeSign = 0;
    private boolean batterySignLocked = false;

    /**
     * Sample system telemetry from background worker threads without blocking UI.
     * Returns [cpuBusyMilliPct, gpuBusyMilliPct, powerMw, powerFlags, thermalStatus, sourceFlags].
     */
    public long[] samplePerfMetrics() {
        long[] out = new long[] { -1L, -1L, -1L, 0L, -1L, 0L };
        long nowMs = SystemClock.elapsedRealtime();

        if (Build.VERSION.SDK_INT >= 36) {
            try {
                SystemHealthManager shm = getSystemService(SystemHealthManager.class);
                if (shm != null) {
                    long cpuInterval = Math.max(1000L, shm.getCpuHeadroomMinIntervalMillis());
                    if (lastCpuHeadroomMs == 0L || nowMs - lastCpuHeadroomMs >= cpuInterval) {
                        lastCpuHeadroomMs = nowMs;
                        try {
                            float headroom = shm.getCpuHeadroom(new CpuHeadroomParams.Builder().build());
                            if (!Float.isNaN(headroom) && !Float.isInfinite(headroom)) {
                                float busy = Math.max(0.0f, Math.min(100.0f, 100.0f - headroom));
                                cachedCpuHeadroomBusyMilliPct = Math.round(busy * 1000.0f);
                            } else {
                                cachedCpuHeadroomBusyMilliPct = -1L;
                            }
                        } catch (Throwable ignored) {
                            cachedCpuHeadroomBusyMilliPct = -1L;
                        }
                    }
                    out[0] = cachedCpuHeadroomBusyMilliPct;

                    long gpuInterval = Math.max(1000L, shm.getGpuHeadroomMinIntervalMillis());
                    if (lastGpuHeadroomMs == 0L || nowMs - lastGpuHeadroomMs >= gpuInterval) {
                        lastGpuHeadroomMs = nowMs;
                        try {
                            float headroom = shm.getGpuHeadroom(new GpuHeadroomParams.Builder().build());
                            if (!Float.isNaN(headroom) && !Float.isInfinite(headroom)) {
                                float busy = Math.max(0.0f, Math.min(100.0f, 100.0f - headroom));
                                cachedGpuHeadroomBusyMilliPct = Math.round(busy * 1000.0f);
                            } else {
                                cachedGpuHeadroomBusyMilliPct = -1L;
                            }
                        } catch (Throwable ignored) {
                            cachedGpuHeadroomBusyMilliPct = -1L;
                        }
                    }
                    out[1] = cachedGpuHeadroomBusyMilliPct;
                }
            } catch (Throwable ignored) {}
        }

        try {
            BatteryManager bm = getSystemService(BatteryManager.class);
            Intent batteryIntent = registerReceiver(null, new IntentFilter(Intent.ACTION_BATTERY_CHANGED));
            int voltageMv = batteryIntent != null ? batteryIntent.getIntExtra(BatteryManager.EXTRA_VOLTAGE, -1) : -1;
            if (voltageMv > 0 && voltageMv < 20) {
                voltageMv *= 1000;
            }
            int status = batteryIntent != null ? batteryIntent.getIntExtra(BatteryManager.EXTRA_STATUS, -1) : -1;
            boolean chargingStatus = status == BatteryManager.BATTERY_STATUS_CHARGING
                    || status == BatteryManager.BATTERY_STATUS_FULL;
            int rawNow = bm != null ? bm.getIntProperty(BatteryManager.BATTERY_PROPERTY_CURRENT_NOW) : Integer.MIN_VALUE;
            int rawAvg = bm != null ? bm.getIntProperty(BatteryManager.BATTERY_PROPERTY_CURRENT_AVERAGE) : Integer.MIN_VALUE;
            int currUa = (rawNow != Integer.MIN_VALUE && rawNow != 0) ? rawNow : rawAvg;
            // AOSP specifies positive current for charging, whereas many Qualcomm/OEM gauges invert the sign.
            if (status == BatteryManager.BATTERY_STATUS_DISCHARGING) {
                int cal = (rawNow != Integer.MIN_VALUE && rawNow != 0) ? rawNow : rawAvg;
                if (cal != Integer.MIN_VALUE && cal != 0) {
                    batteryChargeSign = (cal < 0) ? 1 : -1;
                    batterySignLocked = true;
                }
            } else if (status == BatteryManager.BATTERY_STATUS_CHARGING && !batterySignLocked && batteryChargeSign == 0) {
                int cal = (rawAvg != Integer.MIN_VALUE && Math.abs(rawAvg) >= 50_000) ? rawAvg : rawNow;
                if (cal != Integer.MIN_VALUE && Math.abs(cal) >= 50_000) {
                    batteryChargeSign = (cal > 0) ? 1 : -1;
                }
            }
            if (currUa != Integer.MIN_VALUE && voltageMv > 0) {
                long powerMw = Math.round((Math.abs((double) currUa) * (double) voltageMv) / 1_000_000.0);
                out[2] = powerMw;
                long flags = 1L;
                if (chargingStatus) {
                    flags |= 2L;
                    boolean netCharging = status == BatteryManager.BATTERY_STATUS_FULL
                            || (batteryChargeSign != 0 && Integer.signum(currUa) == batteryChargeSign)
                            || (batteryChargeSign == 0 && currUa > 0);
                    if (netCharging) {
                        flags |= 4L;
                    }
                }
                out[3] = flags;
            }
        } catch (Throwable ignored) {}

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            try {
                PowerManager pm = getSystemService(PowerManager.class);
                if (pm != null) {
                    out[4] = pm.getCurrentThermalStatus();
                }
            } catch (Throwable ignored) {}
        }

        long srcMask = 0L;
        if (out[0] >= 0L) srcMask |= 1L;
        if (out[1] >= 0L) srcMask |= 2L;
        if (out[2] >= 0L) srcMask |= 4L;
        out[5] = srcMask;
        return out;
    }

    /** Fast single-integer thermal poll for background ThermalGovernor when perf HUD is off. */
    public int currentThermalStatus() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            try {
                PowerManager pm = getSystemService(PowerManager.class);
                if (pm != null) {
                    return pm.getCurrentThermalStatus();
                }
            } catch (Throwable ignored) {}
        }
        return -1;
    }
}
