package com.retrobox;

import android.app.Instrumentation;
import android.content.Intent;
import android.os.SystemClock;
import android.view.InputDevice;
import android.view.KeyEvent;
import android.view.MotionEvent;
import androidx.test.ext.junit.runners.AndroidJUnit4;
import androidx.test.platform.app.InstrumentationRegistry;
import org.junit.Test;
import org.junit.runner.RunWith;

import static org.junit.Assert.*;
import static org.junit.Assume.assumeTrue;

@RunWith(AndroidJUnit4.class)
public class GameInputInstrumentedTest {
    private static native int sentMask();
    private static native int menuState();

    private void navigate(int code,int expected) {
        runner.runOnMainSync(() -> {
            for(int action:new int[]{KeyEvent.ACTION_DOWN,KeyEvent.ACTION_UP}) {
                KeyEvent key=new KeyEvent(0,0,action,code,0,0,33,0,0,InputDevice.SOURCE_GAMEPAD);
                assertTrue(activity.dispatchKeyEvent(key));
            }
        });
        long deadline=SystemClock.uptimeMillis()+2500;
        while (menuState()!=expected && SystemClock.uptimeMillis()<deadline) SystemClock.sleep(20);
        assertEquals("Navigation key "+code,expected,menuState());
    }
    private final Instrumentation runner = InstrumentationRegistry.getInstrumentation();
    private MainActivity activity;
    private long down;
    private float density;

    @Test public void nesMapping() {
        int[] keys = {KeyEvent.KEYCODE_BUTTON_B, KeyEvent.KEYCODE_BUTTON_SELECT,
                KeyEvent.KEYCODE_BUTTON_START, KeyEvent.KEYCODE_DPAD_UP, KeyEvent.KEYCODE_DPAD_DOWN,
                KeyEvent.KEYCODE_DPAD_LEFT, KeyEvent.KEYCODE_DPAD_RIGHT, KeyEvent.KEYCODE_BUTTON_A};
        int[] masks = {1, 4, 8, 16, 32, 64, 128, 256};
        for (int i = 0; i < keys.length; i++) assertEquals(masks[i], MainActivity.button(keys[i]));
        assertEquals(0, MainActivity.button(KeyEvent.KEYCODE_BACK));
    }

    private void expect(int mask) {
        long end = SystemClock.uptimeMillis() + 2500;
        while (sentMask() != mask && SystemClock.uptimeMillis() < end) SystemClock.sleep(15);
        assertEquals(mask, sentMask());
    }

    private void touch(int action, float... points) {
        int n = points.length / 2;
        MotionEvent.PointerProperties[] ids = new MotionEvent.PointerProperties[n];
        MotionEvent.PointerCoords[] coords = new MotionEvent.PointerCoords[n];
        if (action == MotionEvent.ACTION_DOWN) down = SystemClock.uptimeMillis();
        for (int i = 0; i < n; i++) {
            ids[i] = new MotionEvent.PointerProperties();
            ids[i].id = 7 - 3 * i;
            ids[i].toolType = MotionEvent.TOOL_TYPE_FINGER;
            coords[i] = new MotionEvent.PointerCoords();
            coords[i].x = points[2*i] * density;
            coords[i].y = points[2*i+1] * density;
        }
        MotionEvent e = MotionEvent.obtain(down, SystemClock.uptimeMillis(), action, n, ids, coords,
                0, 0, 1, 1, 0, 0, InputDevice.SOURCE_TOUCHSCREEN, 0);
        runner.runOnMainSync(() -> activity.dispatchTouchEvent(e));
        e.recycle();
    }

    private void axes(float x, float y, float hat) {
        MotionEvent.PointerProperties id = new MotionEvent.PointerProperties();
        id.id = 0;
        MotionEvent.PointerCoords axes = new MotionEvent.PointerCoords();
        axes.x = x;
        axes.y = y;
        axes.setAxisValue(MotionEvent.AXIS_HAT_X, hat);
        long now = SystemClock.uptimeMillis();
        MotionEvent e = MotionEvent.obtain(now, now, MotionEvent.ACTION_MOVE, 1,
                new MotionEvent.PointerProperties[]{id}, new MotionEvent.PointerCoords[]{axes},
                0, 0, 1, 1, 33, 0, InputDevice.SOURCE_JOYSTICK, 0);
        runner.runOnMainSync(() -> activity.dispatchGenericMotionEvent(e));
        e.recycle();
    }

    // Opt in only on the dedicated 2160 x 1080, 420 dpi landscape AVD with a diagnostic imported.
    @Test public void landscapeP1() {
        assumeTrue("1".equals(InstrumentationRegistry.getArguments().getString("playback")));
        Intent start = new Intent(runner.getTargetContext(), MainActivity.class)
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
        activity = (MainActivity) runner.startActivitySync(start);
        density = activity.getResources().getDisplayMetrics().density;
        SystemClock.sleep(1100);
        navigate(KeyEvent.KEYCODE_BUTTON_R1,1);
        navigate(KeyEvent.KEYCODE_BUTTON_R1,2);
        navigate(KeyEvent.KEYCODE_BUTTON_L1,1);
        navigate(KeyEvent.KEYCODE_BUTTON_X,3);
        navigate(KeyEvent.KEYCODE_BUTTON_B,1);
        navigate(KeyEvent.KEYCODE_BUTTON_START,4);
        navigate(KeyEvent.KEYCODE_BUTTON_B,1);
        navigate(KeyEvent.KEYCODE_BUTTON_L1,0);
        touch(MotionEvent.ACTION_DOWN, 110, 256);
        touch(MotionEvent.ACTION_UP, 110, 256);
        SystemClock.sleep(1500);
        touch(MotionEvent.ACTION_DOWN, 174, 215);
        expect(144);
        touch(MotionEvent.ACTION_POINTER_DOWN | (1 << 8), 174,215, 742,244);
        expect(400);
        touch(MotionEvent.ACTION_POINTER_DOWN | (2 << 8), 174,215, 742,244, 672,284);
        expect(401);
        SystemClock.sleep(1000);
        assertEquals(401, sentMask());
        touch(MotionEvent.ACTION_POINTER_UP | (1 << 8), 174,215, 742,244, 672,284);
        expect(145);
        touch(MotionEvent.ACTION_CANCEL, 174,215);
        expect(0);
        touch(MotionEvent.ACTION_DOWN, 742,244);
        expect(256);
        touch(MotionEvent.ACTION_MOVE, 410,210);
        expect(0);
        touch(MotionEvent.ACTION_UP, 410,210);
        KeyEvent a = new KeyEvent(0, 0, KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_BUTTON_A, 0,
                0, 33, 0, 0, InputDevice.SOURCE_GAMEPAD);
        runner.runOnMainSync(() -> activity.dispatchKeyEvent(a));
        expect(256);
        axes(0.15f, -0.7f, -1);
        expect(336);
        axes(0.6f, -0.4f, 0);
        expect(400);
        axes(0.3f, -0.1f, 0);
        expect(256);
        runner.runOnMainSync(() -> activity.onInputDeviceRemoved(33));
        expect(0);
        runner.runOnMainSync(() -> {
            activity.onInputDeviceAdded(33);
            activity.dispatchKeyEvent(a);
        });
        expect(256);
        runner.runOnMainSync(() -> activity.onWindowFocusChanged(false));
        expect(0);
        runner.runOnMainSync(() -> activity.onWindowFocusChanged(true));
        navigate(KeyEvent.KEYCODE_BUTTON_R1,11);
        navigate(KeyEvent.KEYCODE_DPAD_DOWN,11);
        navigate(KeyEvent.KEYCODE_BUTTON_A,14);
        navigate(KeyEvent.KEYCODE_BUTTON_B,11);
        navigate(KeyEvent.KEYCODE_BUTTON_B,10);
        expect(0);
    }
}
