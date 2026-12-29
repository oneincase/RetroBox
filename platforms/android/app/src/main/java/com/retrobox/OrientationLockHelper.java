package com.retrobox;

import android.content.pm.ActivityInfo;
import android.view.OrientationEventListener;
import android.view.Surface;

/**
 * Coordinates orientation locking so that landscape/portrait lock never crosses
 * between landscape and portrait, while automatically flipping 180 degrees when
 * the device is turned upside down.
 *
 * <p>Landscape lock delegates to {@link ActivityInfo#SCREEN_ORIENTATION_SENSOR_LANDSCAPE}.
 * Portrait lock cannot rely solely on {@link ActivityInfo#SCREEN_ORIENTATION_SENSOR_PORTRAIT}
 * because Android phone configurations with {@code config_allowAllRotations=false} suppress
 * 180-degree reverse-portrait rotations in WindowManager; while portrait-locked, this helper
 * monitors the physical sensor angle and switches between
 * {@link ActivityInfo#SCREEN_ORIENTATION_PORTRAIT} and
 * {@link ActivityInfo#SCREEN_ORIENTATION_REVERSE_PORTRAIT} with cone and dwell hysteresis.
 */
final class OrientationLockHelper {
    static final int HALF_CONE_DEG = 35;
    static final long FLIP_DWELL_MS = 180L;
    static final long FLIP_COOLDOWN_MS = 350L;

    enum FlipAction {
        NONE,
        SCHEDULE,
        CANCEL,
        COMMIT
    }

    static final class Evaluation {
        final FlipAction action;
        final int requestedOrientation;
        final long delayMs;

        private Evaluation(FlipAction action, int requestedOrientation, long delayMs) {
            this.action = action;
            this.requestedOrientation = requestedOrientation;
            this.delayMs = delayMs;
        }

        static Evaluation none() {
            return new Evaluation(FlipAction.NONE, ActivityInfo.SCREEN_ORIENTATION_UNSPECIFIED, 0L);
        }

        static Evaluation schedule(long delayMs) {
            return new Evaluation(FlipAction.SCHEDULE, ActivityInfo.SCREEN_ORIENTATION_UNSPECIFIED, delayMs);
        }

        static Evaluation cancel() {
            return new Evaluation(FlipAction.CANCEL, ActivityInfo.SCREEN_ORIENTATION_UNSPECIFIED, 0L);
        }

        static Evaluation commit(int requestedOrientation) {
            return new Evaluation(FlipAction.COMMIT, requestedOrientation, 0L);
        }
    }

    private boolean landscapeLocked = true;
    private boolean portraitReversed = false;
    private int normalPortraitAngle = -1;
    private Boolean pendingReversed = null;
    private long pendingTargetSinceMs = 0L;
    private long lastFlipMs = 0L;
    private int lastSensorAngle = OrientationEventListener.ORIENTATION_UNKNOWN;

    boolean isLandscapeLocked() {
        return landscapeLocked;
    }

    boolean isPortraitReversed() {
        return portraitReversed;
    }

    int setLandscapeLocked(boolean landscape, boolean canDetectOrientation) {
        boolean modeChanged = this.landscapeLocked != landscape;
        this.landscapeLocked = landscape;
        if (landscape) {
            clearPendingState();
            portraitReversed = false;
            normalPortraitAngle = -1;
            lastFlipMs = 0L;
            lastSensorAngle = OrientationEventListener.ORIENTATION_UNKNOWN;
            return ActivityInfo.SCREEN_ORIENTATION_SENSOR_LANDSCAPE;
        }
        if (!canDetectOrientation) {
            clearPendingState();
            return ActivityInfo.SCREEN_ORIENTATION_SENSOR_PORTRAIT;
        }
        if (modeChanged) {
            clearPendingState();
            portraitReversed = false;
            normalPortraitAngle = -1;
            lastFlipMs = 0L;
        }
        return portraitReversed
                ? ActivityInfo.SCREEN_ORIENTATION_REVERSE_PORTRAIT
                : ActivityInfo.SCREEN_ORIENTATION_PORTRAIT;
    }

    void onSensorDisabled() {
        clearPendingState();
        lastSensorAngle = OrientationEventListener.ORIENTATION_UNKNOWN;
    }

    Evaluation onSensorAngle(
            int orientationDeg,
            long nowMs,
            boolean isDisplayPortrait,
            int displayRotation) {
        lastSensorAngle = orientationDeg;
        return evaluate(nowMs, isDisplayPortrait, displayRotation);
    }

    Evaluation reevaluate(long nowMs, boolean isDisplayPortrait, int displayRotation) {
        return evaluate(nowMs, isDisplayPortrait, displayRotation);
    }

    Evaluation onDwellElapsed(long nowMs, boolean isDisplayPortrait, int displayRotation) {
        if (landscapeLocked || !isDisplayPortrait || pendingReversed == null) {
            return cancelIfPending();
        }
        if (lastSensorAngle == OrientationEventListener.ORIENTATION_UNKNOWN) {
            return cancelIfPending();
        }
        int normalAngle = resolveNormalPortraitAngle(isDisplayPortrait, displayRotation);
        if (normalAngle < 0) {
            return cancelIfPending();
        }
        int targetAngle = pendingReversed ? (normalAngle + 180) % 360 : normalAngle;
        if (shortestAngleDelta(normalizeDegrees(lastSensorAngle), targetAngle) > HALF_CONE_DEG) {
            return cancelIfPending();
        }
        long dwellElapsed = Math.max(0L, nowMs - pendingTargetSinceMs);
        long cooldownRemaining = remainingCooldownMs(nowMs);
        if (dwellElapsed >= FLIP_DWELL_MS && cooldownRemaining == 0L) {
            return commitPending(nowMs);
        }
        long remaining = Math.max(FLIP_DWELL_MS - dwellElapsed, cooldownRemaining);
        return Evaluation.schedule(Math.max(1L, remaining));
    }

    static int normalizeDegrees(int degrees) {
        int m = degrees % 360;
        return m < 0 ? m + 360 : m;
    }

    static int shortestAngleDelta(int a, int b) {
        int d = Math.abs(normalizeDegrees(a - b));
        return d > 180 ? 360 - d : d;
    }

    static int idealSensorAngleForRotation(int surfaceRotation) {
        switch (surfaceRotation) {
            case Surface.ROTATION_0:
                return 0;
            case Surface.ROTATION_90:
                return 270;
            case Surface.ROTATION_180:
                return 180;
            case Surface.ROTATION_270:
                return 90;
            default:
                return -1;
        }
    }

    static boolean isNaturalPortrait(boolean isDisplayPortrait, int displayRotation) {
        if (displayRotation == Surface.ROTATION_90 || displayRotation == Surface.ROTATION_270) {
            return !isDisplayPortrait;
        }
        return isDisplayPortrait;
    }

    private Evaluation evaluate(long nowMs, boolean isDisplayPortrait, int displayRotation) {
        if (landscapeLocked
                || !isDisplayPortrait
                || lastSensorAngle == OrientationEventListener.ORIENTATION_UNKNOWN) {
            return cancelIfPending();
        }
        int normalAngle = resolveNormalPortraitAngle(isDisplayPortrait, displayRotation);
        if (normalAngle < 0) {
            return cancelIfPending();
        }
        int angle = normalizeDegrees(lastSensorAngle);
        int reverseAngle = (normalAngle + 180) % 360;
        Boolean desiredReversed = null;
        if (shortestAngleDelta(angle, reverseAngle) <= HALF_CONE_DEG) {
            desiredReversed = Boolean.TRUE;
        } else if (shortestAngleDelta(angle, normalAngle) <= HALF_CONE_DEG) {
            desiredReversed = Boolean.FALSE;
        }
        if (desiredReversed == null || desiredReversed.booleanValue() == portraitReversed) {
            return cancelIfPending();
        }
        long cooldownRemaining = remainingCooldownMs(nowMs);
        if (pendingReversed == null || !pendingReversed.equals(desiredReversed)) {
            pendingReversed = desiredReversed;
            pendingTargetSinceMs = nowMs;
            return Evaluation.schedule(Math.max(FLIP_DWELL_MS, cooldownRemaining));
        }
        long dwellElapsed = Math.max(0L, nowMs - pendingTargetSinceMs);
        if (dwellElapsed >= FLIP_DWELL_MS && cooldownRemaining == 0L) {
            return commitPending(nowMs);
        }
        return Evaluation.none();
    }

    private int resolveNormalPortraitAngle(boolean isDisplayPortrait, int displayRotation) {
        if (isNaturalPortrait(isDisplayPortrait, displayRotation)) {
            normalPortraitAngle = -1;
            return 0;
        }
        if (normalPortraitAngle < 0 && !portraitReversed) {
            normalPortraitAngle = idealSensorAngleForRotation(displayRotation);
        }
        return normalPortraitAngle;
    }

    private long remainingCooldownMs(long nowMs) {
        if (lastFlipMs <= 0L) {
            return 0L;
        }
        long elapsed = nowMs - lastFlipMs;
        return elapsed >= FLIP_COOLDOWN_MS ? 0L : (FLIP_COOLDOWN_MS - elapsed);
    }

    private Evaluation commitPending(long nowMs) {
        boolean target = pendingReversed;
        portraitReversed = target;
        clearPendingState();
        lastFlipMs = nowMs;
        int requested = target
                ? ActivityInfo.SCREEN_ORIENTATION_REVERSE_PORTRAIT
                : ActivityInfo.SCREEN_ORIENTATION_PORTRAIT;
        return Evaluation.commit(requested);
    }

    private Evaluation cancelIfPending() {
        if (pendingReversed != null) {
            clearPendingState();
            return Evaluation.cancel();
        }
        return Evaluation.none();
    }

    private void clearPendingState() {
        pendingReversed = null;
        pendingTargetSinceMs = 0L;
    }
}
