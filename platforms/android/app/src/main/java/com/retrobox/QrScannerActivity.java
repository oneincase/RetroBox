package com.retrobox;

import android.Manifest;
import android.app.Activity;
import android.content.Context;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.graphics.Bitmap;
import android.graphics.BitmapFactory;
import android.graphics.Canvas;
import android.graphics.Color;
import android.graphics.ImageFormat;
import android.graphics.Matrix;
import android.graphics.Paint;
import android.graphics.SurfaceTexture;
import android.graphics.drawable.GradientDrawable;
import android.hardware.camera2.CameraAccessException;
import android.hardware.camera2.CameraCaptureSession;
import android.hardware.camera2.CameraCharacteristics;
import android.hardware.camera2.CameraDevice;
import android.hardware.camera2.CameraManager;
import android.hardware.camera2.CaptureRequest;
import android.hardware.camera2.params.StreamConfigurationMap;
import android.media.Image;
import android.media.ImageReader;
import android.net.Uri;
import android.os.Bundle;
import android.os.Handler;
import android.os.HandlerThread;
import android.os.VibrationEffect;
import android.os.Vibrator;
import android.util.Size;
import android.util.TypedValue;
import android.view.Gravity;
import android.view.Surface;
import android.view.TextureView;
import android.view.View;
import android.widget.Button;
import android.widget.FrameLayout;
import android.widget.LinearLayout;
import android.widget.TextView;
import android.widget.Toast;

import java.io.InputStream;
import java.nio.ByteBuffer;
import java.util.Arrays;
import java.util.concurrent.atomic.AtomicBoolean;

/**
 * Zero-dependency Camera2 + Gallery QR Scanner backed by pure-Rust ISO/IEC 18004 decoding.
 */
public final class QrScannerActivity extends Activity {
    public static final String EXTRA_IS_ENGLISH = "is_english";
    public static final String EXTRA_QR_PAYLOAD = "qr_payload";

    private static final int REQ_CAMERA = 101;
    private static final int REQ_GALLERY = 102;

    static {
        try {
            System.loadLibrary("retrobox_android");
        } catch (Throwable ignored) {}
    }

    private static native String nativeDecodeQrLuma(byte[] yPlane, int width, int height, int rowStride);
    private static native String nativeDecodeQrRgba(byte[] rgba, int width, int height);

    private boolean isEnglish;
    private TextureView previewView;
    private TextView hintLabel;
    private Button torchBtn;
    private boolean torchOn = false;

    private CameraDevice cameraDevice;
    private CameraCaptureSession captureSession;
    private CaptureRequest.Builder previewRequest;
    private ImageReader imageReader;
    private Size previewSize = new Size(1280, 720);
    private int sensorOrientation = 90;
    private String backCameraId;

    private HandlerThread bgThread;
    private Handler bgHandler;
    private final AtomicBoolean decoding = new AtomicBoolean(false);
    private final AtomicBoolean delivered = new AtomicBoolean(false);
    private long lastDecodeMs = 0L;
    private byte[] yScratch;

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        isEnglish = getIntent().getBooleanExtra(EXTRA_IS_ENGLISH, false);
        buildUi();
        startBgThread();
        if (checkSelfPermission(Manifest.permission.CAMERA) == PackageManager.PERMISSION_GRANTED) {
            setupTextureReady();
        } else {
            requestPermissions(new String[] { Manifest.permission.CAMERA }, REQ_CAMERA);
        }
    }

    private void buildUi() {
        FrameLayout root = new FrameLayout(this);
        root.setBackgroundColor(Color.parseColor("#08111F"));

        previewView = new TextureView(this);
        root.addView(previewView, new FrameLayout.LayoutParams(
                FrameLayout.LayoutParams.MATCH_PARENT, FrameLayout.LayoutParams.MATCH_PARENT));

        ViewfinderOverlay overlay = new ViewfinderOverlay(this);
        root.addView(overlay, new FrameLayout.LayoutParams(
                FrameLayout.LayoutParams.MATCH_PARENT, FrameLayout.LayoutParams.MATCH_PARENT));

        hintLabel = new TextView(this);
        hintLabel.setText(isEnglish
                ? "Point at RetroBox invite QR code"
                : "对准另一台设备屏幕上的 RetroBox 联机二维码");
        hintLabel.setTextColor(Color.WHITE);
        hintLabel.setTextSize(TypedValue.COMPLEX_UNIT_SP, 15);
        hintLabel.setGravity(Gravity.CENTER);
        hintLabel.setPadding(dp(18), dp(10), dp(18), dp(10));
        GradientDrawable hintBg = new GradientDrawable();
        hintBg.setColor(0xB808111F);
        hintBg.setCornerRadius(dp(18));
        hintLabel.setBackground(hintBg);
        FrameLayout.LayoutParams hintLp = new FrameLayout.LayoutParams(
                FrameLayout.LayoutParams.WRAP_CONTENT, FrameLayout.LayoutParams.WRAP_CONTENT);
        hintLp.gravity = Gravity.TOP | Gravity.CENTER_HORIZONTAL;
        hintLp.topMargin = dp(56);
        hintLp.leftMargin = dp(24);
        hintLp.rightMargin = dp(24);
        root.addView(hintLabel, hintLp);

        LinearLayout bar = new LinearLayout(this);
        bar.setOrientation(LinearLayout.HORIZONTAL);
        bar.setGravity(Gravity.CENTER);

        torchBtn = makePillButton(isEnglish ? "Torch Off" : "手电筒", 0xFF1E293B);
        torchBtn.setOnClickListener(v -> toggleTorch());
        Button galleryBtn = makePillButton(isEnglish ? "From Gallery" : "相册选图", 0xFF0284C7);
        galleryBtn.setOnClickListener(v -> pickGalleryImage());
        Button cancelBtn = makePillButton(isEnglish ? "Cancel" : "取消", 0xFF334155);
        cancelBtn.setOnClickListener(v -> {
            setResult(RESULT_CANCELED);
            finish();
        });

        LinearLayout.LayoutParams btnLp = new LinearLayout.LayoutParams(0, dp(44), 1f);
        btnLp.leftMargin = dp(6);
        btnLp.rightMargin = dp(6);
        bar.addView(torchBtn, btnLp);
        bar.addView(galleryBtn, btnLp);
        bar.addView(cancelBtn, btnLp);

        FrameLayout.LayoutParams barLp = new FrameLayout.LayoutParams(
                FrameLayout.LayoutParams.MATCH_PARENT, FrameLayout.LayoutParams.WRAP_CONTENT);
        barLp.gravity = Gravity.BOTTOM;
        barLp.bottomMargin = dp(38);
        barLp.leftMargin = dp(18);
        barLp.rightMargin = dp(18);
        root.addView(bar, barLp);

        setContentView(root);
    }

    private Button makePillButton(String label, int color) {
        Button b = new Button(this);
        b.setText(label);
        b.setAllCaps(false);
        b.setTextColor(Color.WHITE);
        b.setTextSize(TypedValue.COMPLEX_UNIT_SP, 13.5f);
        GradientDrawable bg = new GradientDrawable();
        bg.setColor(color);
        bg.setCornerRadius(dp(22));
        bg.setStroke(dp(1), 0x44FFFFFF);
        b.setBackground(bg);
        return b;
    }

    private int dp(int v) {
        return Math.round(TypedValue.applyDimension(
                TypedValue.COMPLEX_UNIT_DIP, v, getResources().getDisplayMetrics()));
    }

    private void startBgThread() {
        bgThread = new HandlerThread("retrobox-qr-cam");
        bgThread.start();
        bgHandler = new Handler(bgThread.getLooper());
    }

    private void stopBgThread() {
        if (bgThread != null) {
            bgThread.quitSafely();
            try {
                bgThread.join(400);
            } catch (InterruptedException ignored) {}
            bgThread = null;
            bgHandler = null;
        }
    }

    private void setupTextureReady() {
        if (previewView.isAvailable()) {
            openCamera(previewView.getWidth(), previewView.getHeight());
        } else {
            previewView.setSurfaceTextureListener(new TextureView.SurfaceTextureListener() {
                @Override public void onSurfaceTextureAvailable(SurfaceTexture st, int w, int h) {
                    openCamera(w, h);
                }
                @Override public void onSurfaceTextureSizeChanged(SurfaceTexture st, int w, int h) {
                    applyPreviewTransform(w, h);
                }
                @Override public boolean onSurfaceTextureDestroyed(SurfaceTexture st) { return true; }
                @Override public void onSurfaceTextureUpdated(SurfaceTexture st) {}
            });
        }
    }

    @Override
    public void onRequestPermissionsResult(int req, String[] perms, int[] results) {
        if (req == REQ_CAMERA) {
            if (results.length > 0 && results[0] == PackageManager.PERMISSION_GRANTED) {
                setupTextureReady();
            } else {
                torchBtn.setVisibility(View.GONE);
                hintLabel.setText(isEnglish
                        ? "Camera permission denied — choose a QR image from Gallery"
                        : "未授与相机权限，可点击下方「相册选图」识别二维码截图");
            }
        }
    }

    private void openCamera(int viewW, int viewH) {
        CameraManager cm = (CameraManager) getSystemService(Context.CAMERA_SERVICE);
        if (cm == null) return;
        try {
            String chosen = null;
            for (String id : cm.getCameraIdList()) {
                CameraCharacteristics cc = cm.getCameraCharacteristics(id);
                Integer facing = cc.get(CameraCharacteristics.LENS_FACING);
                if (facing != null && facing == CameraCharacteristics.LENS_FACING_BACK) {
                    chosen = id;
                    break;
                }
                if (chosen == null) chosen = id;
            }
            if (chosen == null) {
                runOnUiThread(() -> hintLabel.setText(isEnglish
                        ? "No camera detected — use Gallery import"
                        : "未检测到摄像头，请使用下方「相册选图」"));
                return;
            }
            backCameraId = chosen;
            CameraCharacteristics cc = cm.getCameraCharacteristics(chosen);
            Integer orient = cc.get(CameraCharacteristics.SENSOR_ORIENTATION);
            if (orient != null) sensorOrientation = orient;
            Boolean hasFlash = cc.get(CameraCharacteristics.FLASH_INFO_AVAILABLE);
            if (hasFlash == null || !hasFlash) {
                runOnUiThread(() -> torchBtn.setVisibility(View.GONE));
            }
            StreamConfigurationMap map = cc.get(CameraCharacteristics.SCALER_STREAM_CONFIGURATION_MAP);
            if (map != null) {
                Size[] yuv = map.getOutputSizes(ImageFormat.YUV_420_888);
                if (yuv != null) {
                    Size best = null;
                    for (Size s : yuv) {
                        if (s.getWidth() >= 640 && s.getWidth() <= 1280
                                && s.getHeight() >= 480 && s.getHeight() <= 960) {
                            if (best == null || (s.getWidth() * s.getHeight() > best.getWidth() * best.getHeight())) {
                                best = s;
                            }
                        }
                    }
                    if (best != null) previewSize = best;
                    else if (yuv.length > 0) previewSize = yuv[0];
                }
            }

            runOnUiThread(() -> applyPreviewTransform(viewW, viewH));
            imageReader = ImageReader.newInstance(previewSize.getWidth(), previewSize.getHeight(), ImageFormat.YUV_420_888, 2);
            imageReader.setOnImageAvailableListener(reader -> {
                try (Image img = reader.acquireLatestImage()) {
                    if (img == null || delivered.get()) return;
                    long now = System.currentTimeMillis();
                    if (now - lastDecodeMs < 130 || !decoding.compareAndSet(false, true)) return;
                    lastDecodeMs = now;
                    try {
                        Image.Plane yPlane = img.getPlanes()[0];
                        ByteBuffer buf = yPlane.getBuffer();
                        int w = img.getWidth();
                        int h = img.getHeight();
                        int rowStride = yPlane.getRowStride();
                        int pixelStride = yPlane.getPixelStride();
                        String decoded;
                        if (pixelStride == 1) {
                            int len = buf.remaining();
                            if (yScratch == null || yScratch.length < len) {
                                yScratch = new byte[len];
                            }
                            buf.get(yScratch, 0, len);
                            decoded = nativeDecodeQrLuma(yScratch, w, h, rowStride);
                        } else {
                            int needed = w * h;
                            if (yScratch == null || yScratch.length < needed) {
                                yScratch = new byte[needed];
                            }
                            int base = buf.position();
                            int limit = buf.limit();
                            for (int r = 0; r < h; r++) {
                                int rowStart = base + r * rowStride;
                                for (int c = 0; c < w; c++) {
                                    int idx = rowStart + c * pixelStride;
                                    yScratch[r * w + c] = idx < limit ? buf.get(idx) : 0;
                                }
                            }
                            decoded = nativeDecodeQrLuma(yScratch, w, h, w);
                        }
                        if (decoded != null && !decoded.isEmpty()) {
                            deliverSuccess(decoded);
                        }
                    } finally {
                        decoding.set(false);
                    }
                } catch (Throwable ignored) {}
            }, bgHandler);

            if (checkSelfPermission(Manifest.permission.CAMERA) == PackageManager.PERMISSION_GRANTED) {
                cm.openCamera(chosen, new CameraDevice.StateCallback() {
                    @Override public void onOpened(CameraDevice cam) {
                        cameraDevice = cam;
                        startPreviewSession();
                    }
                    @Override public void onDisconnected(CameraDevice cam) {
                        cam.close();
                        cameraDevice = null;
                    }
                    @Override public void onError(CameraDevice cam, int err) {
                        cam.close();
                        cameraDevice = null;
                    }
                }, bgHandler);
            }
        } catch (CameraAccessException | SecurityException e) {
            runOnUiThread(() -> hintLabel.setText(isEnglish
                    ? "Camera unavailable — choose QR image from Gallery"
                    : "相机打开失败，可点击下方「相册选图」"));
        }
    }

    private void startPreviewSession() {
        SurfaceTexture st = previewView.getSurfaceTexture();
        if (st == null || cameraDevice == null || imageReader == null) return;
        st.setDefaultBufferSize(previewSize.getWidth(), previewSize.getHeight());
        Surface previewSurface = new Surface(st);
        Surface readerSurface = imageReader.getSurface();
        try {
            previewRequest = cameraDevice.createCaptureRequest(CameraDevice.TEMPLATE_PREVIEW);
            previewRequest.addTarget(previewSurface);
            previewRequest.addTarget(readerSurface);
            previewRequest.set(CaptureRequest.CONTROL_AF_MODE, CaptureRequest.CONTROL_AF_MODE_CONTINUOUS_PICTURE);
            previewRequest.set(CaptureRequest.CONTROL_AE_MODE, CaptureRequest.CONTROL_AE_MODE_ON);
            cameraDevice.createCaptureSession(Arrays.asList(previewSurface, readerSurface), new CameraCaptureSession.StateCallback() {
                @Override public void onConfigured(CameraCaptureSession session) {
                    if (cameraDevice == null) return;
                    captureSession = session;
                    try {
                        session.setRepeatingRequest(previewRequest.build(), null, bgHandler);
                    } catch (CameraAccessException ignored) {}
                }
                @Override public void onConfigureFailed(CameraCaptureSession session) {}
            }, bgHandler);
        } catch (CameraAccessException ignored) {}
    }

    private void applyPreviewTransform(int viewW, int viewH) {
        if (previewView == null || viewW <= 0 || viewH <= 0) return;
        Matrix m = new Matrix();
        float srcW = (sensorOrientation == 90 || sensorOrientation == 270) ? previewSize.getHeight() : previewSize.getWidth();
        float srcH = (sensorOrientation == 90 || sensorOrientation == 270) ? previewSize.getWidth() : previewSize.getHeight();
        float scale = Math.max(viewW / srcW, viewH / srcH);
        float dx = (viewW - srcW * scale) * 0.5f;
        float dy = (viewH - srcH * scale) * 0.5f;
        m.setScale((srcW * scale) / viewW, (srcH * scale) / viewH, viewW * 0.5f, viewH * 0.5f);
        m.postTranslate(0, 0);
        if (Math.abs(dx) > 1e4f && Math.abs(dy) > 1e4f) {
            m.reset();
        }
        previewView.setTransform(m);
    }

    private void toggleTorch() {
        if (captureSession == null || previewRequest == null) return;
        torchOn = !torchOn;
        torchBtn.setText(torchOn ? (isEnglish ? "Torch On" : "关闭照明") : (isEnglish ? "Torch Off" : "手电筒"));
        try {
            previewRequest.set(CaptureRequest.FLASH_MODE,
                    torchOn ? CaptureRequest.FLASH_MODE_TORCH : CaptureRequest.FLASH_MODE_OFF);
            captureSession.setRepeatingRequest(previewRequest.build(), null, bgHandler);
        } catch (CameraAccessException ignored) {}
    }

    private void pickGalleryImage() {
        try {
            Intent intent = new Intent(Intent.ACTION_GET_CONTENT);
            intent.addCategory(Intent.CATEGORY_OPENABLE);
            intent.setType("image/*");
            startActivityForResult(intent, REQ_GALLERY);
        } catch (Exception e) {
            Toast.makeText(this, isEnglish ? "No gallery app found" : "未找到相册应用", Toast.LENGTH_SHORT).show();
        }
    }

    @Override
    protected void onActivityResult(int req, int res, Intent data) {
        super.onActivityResult(req, res, data);
        if (req == REQ_GALLERY && res == RESULT_OK && data != null && data.getData() != null) {
            Uri uri = data.getData();
            if (bgHandler != null) {
                bgHandler.post(() -> decodeGalleryUri(uri));
            }
        }
    }

    private void decodeGalleryUri(Uri uri) {
        try (InputStream in = getContentResolver().openInputStream(uri)) {
            if (in == null) return;
            Bitmap bmp = BitmapFactory.decodeStream(in);
            if (bmp == null) return;
            int w = bmp.getWidth();
            int h = bmp.getHeight();
            if (w > 1280 || h > 1280) {
                float s = 1280f / Math.max(w, h);
                Bitmap scaled = Bitmap.createScaledBitmap(bmp, Math.max(21, Math.round(w * s)), Math.max(21, Math.round(h * s)), true);
                if (scaled != bmp) bmp.recycle();
                bmp = scaled;
            }
            if (bmp.getConfig() != Bitmap.Config.ARGB_8888) {
                Bitmap copy = bmp.copy(Bitmap.Config.ARGB_8888, false);
                bmp.recycle();
                bmp = copy;
            }
            if (bmp == null) return;
            int bw = bmp.getWidth();
            int bh = bmp.getHeight();
            int[] pixels = new int[bw * bh];
            bmp.getPixels(pixels, 0, bw, 0, 0, bw, bh);
            bmp.recycle();

            byte[] rgba = new byte[pixels.length * 4];
            for (int i = 0; i < pixels.length; i++) {
                int argb = pixels[i];
                int o = i * 4;
                rgba[o] = (byte) ((argb >> 16) & 0xFF);
                rgba[o + 1] = (byte) ((argb >> 8) & 0xFF);
                rgba[o + 2] = (byte) (argb & 0xFF);
                rgba[o + 3] = (byte) ((argb >>> 24) & 0xFF);
            }
            String decoded = nativeDecodeQrRgba(rgba, bw, bh);
            if (decoded != null && !decoded.isEmpty()) {
                deliverSuccess(decoded);
            } else {
                runOnUiThread(() -> Toast.makeText(this,
                        isEnglish ? "No valid QR code found in image" : "未在图片中识别到有效二维码",
                        Toast.LENGTH_SHORT).show());
            }
        } catch (Throwable t) {
            runOnUiThread(() -> Toast.makeText(this,
                    isEnglish ? "Failed to read image" : "图片读取失败",
                    Toast.LENGTH_SHORT).show());
        }
    }

    private void deliverSuccess(String payload) {
        if (!delivered.compareAndSet(false, true)) return;
        try {
            Vibrator vib = (Vibrator) getSystemService(Context.VIBRATOR_SERVICE);
            if (vib != null && vib.hasVibrator()) {
                vib.vibrate(VibrationEffect.createOneShot(45, VibrationEffect.DEFAULT_AMPLITUDE));
            }
        } catch (Throwable ignored) {}
        runOnUiThread(() -> {
            Intent out = new Intent();
            out.putExtra(EXTRA_QR_PAYLOAD, payload);
            setResult(RESULT_OK, out);
            finish();
        });
    }

    private void closeCamera() {
        if (captureSession != null) {
            try { captureSession.close(); } catch (Throwable ignored) {}
            captureSession = null;
        }
        if (cameraDevice != null) {
            try { cameraDevice.close(); } catch (Throwable ignored) {}
            cameraDevice = null;
        }
        if (imageReader != null) {
            try { imageReader.close(); } catch (Throwable ignored) {}
            imageReader = null;
        }
    }

    @Override
    protected void onPause() {
        closeCamera();
        super.onPause();
    }

    @Override
    protected void onDestroy() {
        closeCamera();
        stopBgThread();
        super.onDestroy();
    }

    private static final class ViewfinderOverlay extends View {
        private final Paint scrimPaint = new Paint(Paint.ANTI_ALIAS_FLAG);
        private final Paint borderPaint = new Paint(Paint.ANTI_ALIAS_FLAG);
        private final Paint cornerPaint = new Paint(Paint.ANTI_ALIAS_FLAG);

        ViewfinderOverlay(Context ctx) {
            super(ctx);
            scrimPaint.setColor(0x8808111F);
            borderPaint.setColor(0x5594A3B8);
            borderPaint.setStyle(Paint.Style.STROKE);
            borderPaint.setStrokeWidth(3f);
            cornerPaint.setColor(0xFF38BDF8);
            cornerPaint.setStyle(Paint.Style.STROKE);
            cornerPaint.setStrokeWidth(9f);
            cornerPaint.setStrokeCap(Paint.Cap.ROUND);
        }

        @Override
        protected void onDraw(Canvas canvas) {
            int w = getWidth();
            int h = getHeight();
            float box = Math.min(w, h) * 0.66f;
            float left = (w - box) * 0.5f;
            float top = (h - box) * 0.45f;
            float right = left + box;
            float bottom = top + box;

            canvas.drawRect(0, 0, w, top, scrimPaint);
            canvas.drawRect(0, bottom, w, h, scrimPaint);
            canvas.drawRect(0, top, left, bottom, scrimPaint);
            canvas.drawRect(right, top, w, bottom, scrimPaint);
            canvas.drawRect(left, top, right, bottom, borderPaint);

            float arm = box * 0.12f;
            // TL
            canvas.drawLine(left, top + arm, left, top, cornerPaint);
            canvas.drawLine(left, top, left + arm, top, cornerPaint);
            // TR
            canvas.drawLine(right - arm, top, right, top, cornerPaint);
            canvas.drawLine(right, top, right, top + arm, cornerPaint);
            // BL
            canvas.drawLine(left, bottom - arm, left, bottom, cornerPaint);
            canvas.drawLine(left, bottom, left + arm, bottom, cornerPaint);
            // BR
            canvas.drawLine(right - arm, bottom, right, bottom, cornerPaint);
            canvas.drawLine(right, bottom - arm, right, bottom, cornerPaint);
        }
    }
}
