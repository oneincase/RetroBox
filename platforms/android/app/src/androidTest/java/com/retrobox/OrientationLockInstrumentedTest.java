package com.retrobox;

import static org.junit.Assert.*;

import android.content.ComponentName;
import android.content.Context;
import android.content.pm.ActivityInfo;
import android.content.pm.PackageManager;
import android.view.OrientationEventListener;
import android.view.Surface;
import androidx.test.ext.junit.runners.AndroidJUnit4;
import androidx.test.platform.app.InstrumentationRegistry;
import org.junit.Test;
import org.junit.runner.RunWith;

@RunWith(AndroidJUnit4.class)
public class OrientationLockInstrumentedTest {
    @Test
    public void manifestRequestsSensorLandscape() throws Exception {
        Context context = InstrumentationRegistry.getInstrumentation().getTargetContext();
        ActivityInfo info = context.getPackageManager().getActivityInfo(
                new ComponentName(context, MainActivity.class),
                PackageManager.GET_META_DATA);
        assertEquals(ActivityInfo.SCREEN_ORIENTATION_SENSOR_LANDSCAPE, info.screenOrientation);
    }

    @Test
    public void landscapeLockUsesSensorLandscapeAndIgnoresPortraitFlip() {
        OrientationLockHelper helper = new OrientationLockHelper();
        assertEquals(
                ActivityInfo.SCREEN_ORIENTATION_SENSOR_LANDSCAPE,
                helper.setLandscapeLocked(true, true));
        assertTrue(helper.isLandscapeLocked());
        assertEquals(
                OrientationLockHelper.FlipAction.NONE,
                helper.onSensorAngle(180, 1000L, false, Surface.ROTATION_90).action);
        assertEquals(
                OrientationLockHelper.FlipAction.NONE,
                helper.onSensorAngle(0, 2000L, false, Surface.ROTATION_270).action);
    }

    @Test
    public void portraitLockFlipsOnReversalAndStaysPortraitSideways() {
        OrientationLockHelper helper = new OrientationLockHelper();
        assertEquals(
                ActivityInfo.SCREEN_ORIENTATION_PORTRAIT,
                helper.setLandscapeLocked(false, true));
        assertFalse(helper.isPortraitReversed());

        // Sideways angles (90 / 270) and flat (-1) never flip or leave portrait.
        assertEquals(
                OrientationLockHelper.FlipAction.NONE,
                helper.onSensorAngle(90, 100L, true, Surface.ROTATION_0).action);
        assertEquals(
                OrientationLockHelper.FlipAction.NONE,
                helper.onSensorAngle(270, 200L, true, Surface.ROTATION_0).action);
        assertEquals(
                OrientationLockHelper.FlipAction.NONE,
                helper.onSensorAngle(
                        OrientationEventListener.ORIENTATION_UNKNOWN,
                        300L,
                        true,
                        Surface.ROTATION_0).action);

        // Entering the reversed cone schedules a dwell timer; moving out cancels it.
        OrientationLockHelper.Evaluation jitter =
                helper.onSensorAngle(175, 400L, true, Surface.ROTATION_0);
        assertEquals(OrientationLockHelper.FlipAction.SCHEDULE, jitter.action);
        assertEquals(OrientationLockHelper.FLIP_DWELL_MS, jitter.delayMs);
        assertEquals(
                OrientationLockHelper.FlipAction.CANCEL,
                helper.onSensorAngle(120, 460L, true, Surface.ROTATION_0).action);

        // Sustained upside-down orientation commits SCREEN_ORIENTATION_REVERSE_PORTRAIT.
        OrientationLockHelper.Evaluation startFlip =
                helper.onSensorAngle(180, 600L, true, Surface.ROTATION_0);
        assertEquals(OrientationLockHelper.FlipAction.SCHEDULE, startFlip.action);
        assertEquals(
                OrientationLockHelper.FlipAction.NONE,
                helper.onSensorAngle(182, 660L, true, Surface.ROTATION_0).action);
        OrientationLockHelper.Evaluation commitReverse =
                helper.onDwellElapsed(800L, true, Surface.ROTATION_0);
        assertEquals(OrientationLockHelper.FlipAction.COMMIT, commitReverse.action);
        assertEquals(ActivityInfo.SCREEN_ORIENTATION_REVERSE_PORTRAIT, commitReverse.requestedOrientation);
        assertTrue(helper.isPortraitReversed());

        // Sideways angles while upside-down must keep reverse portrait.
        assertEquals(
                OrientationLockHelper.FlipAction.NONE,
                helper.onSensorAngle(90, 850L, true, Surface.ROTATION_180).action);

        // Flipping upright within cooldown reschedules, then commits SCREEN_ORIENTATION_PORTRAIT.
        OrientationLockHelper.Evaluation uprightEarly =
                helper.onSensorAngle(355, 900L, true, Surface.ROTATION_180);
        assertEquals(OrientationLockHelper.FlipAction.SCHEDULE, uprightEarly.action);
        assertTrue(uprightEarly.delayMs >= OrientationLockHelper.FLIP_DWELL_MS);
        OrientationLockHelper.Evaluation commitUpright =
                helper.onDwellElapsed(1200L, true, Surface.ROTATION_180);
        assertEquals(OrientationLockHelper.FlipAction.COMMIT, commitUpright.action);
        assertEquals(ActivityInfo.SCREEN_ORIENTATION_PORTRAIT, commitUpright.requestedOrientation);
        assertFalse(helper.isPortraitReversed());
    }

    @Test
    public void portraitLockReevaluatesAfterTransitionAndSupportsLandscapeNaturalDevices() {
        OrientationLockHelper helper = new OrientationLockHelper();
        helper.setLandscapeLocked(false, true);

        // Sensor arrives at 180 while display is still landscape during transition.
        assertEquals(
                OrientationLockHelper.FlipAction.NONE,
                helper.onSensorAngle(180, 100L, false, Surface.ROTATION_90).action);
        // Once display finishes rotating to portrait, reevaluate picks up the cached 180 reading.
        OrientationLockHelper.Evaluation scheduled =
                helper.reevaluate(200L, true, Surface.ROTATION_0);
        assertEquals(OrientationLockHelper.FlipAction.SCHEDULE, scheduled.action);
        OrientationLockHelper.Evaluation committed =
                helper.onDwellElapsed(400L, true, Surface.ROTATION_0);
        assertEquals(OrientationLockHelper.FlipAction.COMMIT, committed.action);
        assertEquals(ActivityInfo.SCREEN_ORIENTATION_REVERSE_PORTRAIT, committed.requestedOrientation);

        // Landscape-natural tablet where SCREEN_ORIENTATION_PORTRAIT settles at ROTATION_270 (90 deg).
        OrientationLockHelper tablet = new OrientationLockHelper();
        tablet.setLandscapeLocked(false, true);
        assertEquals(
                OrientationLockHelper.FlipAction.NONE,
                tablet.onSensorAngle(95, 100L, true, Surface.ROTATION_270).action);
        assertEquals(
                OrientationLockHelper.FlipAction.SCHEDULE,
                tablet.onSensorAngle(272, 200L, true, Surface.ROTATION_270).action);
        OrientationLockHelper.Evaluation tabletFlip =
                tablet.onDwellElapsed(400L, true, Surface.ROTATION_270);
        assertEquals(OrientationLockHelper.FlipAction.COMMIT, tabletFlip.action);
        assertEquals(ActivityInfo.SCREEN_ORIENTATION_REVERSE_PORTRAIT, tabletFlip.requestedOrientation);
    }

    @Test
    public void portraitLockWithoutSensorFallsBackToSensorPortrait() {
        OrientationLockHelper helper = new OrientationLockHelper();
        assertEquals(
                ActivityInfo.SCREEN_ORIENTATION_SENSOR_PORTRAIT,
                helper.setLandscapeLocked(false, false));
    }
}
