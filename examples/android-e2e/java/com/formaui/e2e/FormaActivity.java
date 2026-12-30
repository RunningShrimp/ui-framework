package com.formaui.e2e;

import android.app.Activity;
import android.content.res.Configuration;
import android.graphics.Insets;
import android.os.Build;
import android.os.Bundle;
import android.provider.Settings;
import android.view.Choreographer;
import android.view.View;
import android.view.WindowInsets;
import android.window.OnBackInvokedCallback;
import android.window.OnBackInvokedDispatcher;

/**
 * Modern Android host Activity for FormaUI (replaces deprecated NativeActivity).
 *
 * <p>Owns the {@link FormaSurfaceView}, drives VSync ticks via {@link Choreographer},
 * forwards {@link WindowInsets}, Material You / dark mode environment updates, and
 * API 33+ Predictive Back events into Rust over JNI.
 */
public final class FormaActivity extends Activity implements Choreographer.FrameCallback {
    private FormaSurfaceView surfaceView;
    private boolean vsyncRunning;
    private Object backRegistration;

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        surfaceView = new FormaSurfaceView(this);
        FormaSurfaceView.nativeOnDisplayDensity(readDisplayDensity());
        surfaceView.setOnApplyWindowInsetsListener(new View.OnApplyWindowInsetsListener() {
            @Override
            public WindowInsets onApplyWindowInsets(View view, WindowInsets insets) {
                dispatchSafeArea(insets);
                return view.onApplyWindowInsets(insets);
            }
        });
        setContentView(surfaceView);
        surfaceView.requestFocus();
        dispatchEnvironment(getResources().getConfiguration());
        if (Build.VERSION.SDK_INT >= 33) {
            backRegistration = Api33Back.register(this);
        }
    }

    @Override
    protected void onResume() {
        super.onResume();
        if (surfaceView != null) {
            surfaceView.requestApplyInsets();
            startVsync();
        }
    }

    @Override
    protected void onPause() {
        stopVsync();
        super.onPause();
    }

    @Override
    protected void onDestroy() {
        stopVsync();
        if (Build.VERSION.SDK_INT >= 33 && backRegistration != null) {
            Api33Back.unregister(this, backRegistration);
            backRegistration = null;
        }
        if (surfaceView != null) {
            surfaceView.detachHost();
            FormaSurfaceView.nativeShutdown();
            surfaceView = null;
        }
        super.onDestroy();
    }

    @Override
    public void onConfigurationChanged(Configuration newConfig) {
        super.onConfigurationChanged(newConfig);
        FormaSurfaceView.nativeOnDisplayDensity(readDisplayDensity());
        dispatchEnvironment(newConfig);
        if (surfaceView != null) {
            surfaceView.requestApplyInsets();
        }
    }

    @Override
    public void doFrame(long frameTimeNanos) {
        if (!vsyncRunning || surfaceView == null) {
            return;
        }
        boolean keepRunning = surfaceView.onVsync(frameTimeNanos);
        if (!keepRunning) {
            vsyncRunning = false;
            finish();
            return;
        }
        Choreographer.getInstance().postFrameCallback(this);
    }

    private void startVsync() {
        if (!vsyncRunning) {
            vsyncRunning = true;
            Choreographer.getInstance().postFrameCallback(this);
        }
    }

    private void stopVsync() {
        if (vsyncRunning) {
            vsyncRunning = false;
            Choreographer.getInstance().removeFrameCallback(this);
        }
    }

    private float readDisplayDensity() {
        float density = getResources().getDisplayMetrics().density;
        return Float.isFinite(density) && density > 0.0f ? density : 1.0f;
    }

    private static float normalizeInsetDp(float px, float density) {
        if (!Float.isFinite(px) || !Float.isFinite(density) || density <= 0.0f) {
            return 0.0f;
        }
        float dp = px / density;
        return Float.isFinite(dp) ? Math.max(0.0f, dp) : 0.0f;
    }

    private void dispatchSafeArea(WindowInsets insets) {
        if (insets == null) {
            return;
        }
        float density = readDisplayDensity();
        float topPx;
        float rightPx;
        float bottomPx;
        float leftPx;
        if (Build.VERSION.SDK_INT >= 30) {
            float[] raw = Api30Insets.extract(insets);
            topPx = raw[0];
            rightPx = raw[1];
            bottomPx = raw[2];
            leftPx = raw[3];
        } else {
            topPx = legacyTop(insets);
            rightPx = legacyRight(insets);
            bottomPx = legacyBottom(insets);
            leftPx = legacyLeft(insets);
        }
        FormaSurfaceView.nativeOnSafeArea(
                normalizeInsetDp(topPx, density),
                normalizeInsetDp(rightPx, density),
                normalizeInsetDp(bottomPx, density),
                normalizeInsetDp(leftPx, density));
    }

    @SuppressWarnings("deprecation")
    private static int legacyTop(WindowInsets insets) {
        return insets.getSystemWindowInsetTop();
    }

    @SuppressWarnings("deprecation")
    private static int legacyRight(WindowInsets insets) {
        return insets.getSystemWindowInsetRight();
    }

    @SuppressWarnings("deprecation")
    private static int legacyBottom(WindowInsets insets) {
        return insets.getSystemWindowInsetBottom();
    }

    @SuppressWarnings("deprecation")
    private static int legacyLeft(WindowInsets insets) {
        return insets.getSystemWindowInsetLeft();
    }

    private void dispatchEnvironment(Configuration config) {
        if (config == null) {
            return;
        }
        boolean isDark = (config.uiMode & Configuration.UI_MODE_NIGHT_MASK)
                == Configuration.UI_MODE_NIGHT_YES;
        boolean reducedMotion = readReducedMotion();
        boolean hasAccent = false;
        int accentArgb = 0;
        if (Build.VERSION.SDK_INT >= 31) {
            try {
                accentArgb = Api31Accent.read(this);
                hasAccent = true;
            } catch (RuntimeException ignored) {
                hasAccent = false;
            }
        }
        boolean highContrast = readHighContrast();
        FormaSurfaceView.nativeOnEnvironment(isDark, highContrast, reducedMotion, hasAccent, accentArgb);
    }

    private boolean readHighContrast() {
        try {
            return Settings.Secure.getInt(
                    getContentResolver(), "high_text_contrast_enabled", 0) != 0;
        } catch (RuntimeException ignored) {
            return false;
        }
    }

    private boolean readReducedMotion() {
        try {
            float scale = Settings.Global.getFloat(
                    getContentResolver(), Settings.Global.ANIMATOR_DURATION_SCALE, 1.0f);
            return Float.isFinite(scale) && scale == 0.0f;
        } catch (RuntimeException ignored) {
            return false;
        }
    }

    /** Isolated API 30+ WindowInsets helper so API 24-29 verification never resolves Insets. */
    private static final class Api30Insets {
        static float[] extract(WindowInsets insets) {
            int mask = WindowInsets.Type.statusBars()
                    | WindowInsets.Type.navigationBars()
                    | WindowInsets.Type.displayCutout()
                    | WindowInsets.Type.ime();
            Insets merged = insets.getInsets(mask);
            return new float[] {merged.top, merged.right, merged.bottom, merged.left};
        }
    }

    /** Isolated API 31+ Material You dynamic accent helper. */
    private static final class Api31Accent {
        static int read(Activity activity) {
            return activity.getColor(android.R.color.system_accent1_500);
        }
    }

    /** Isolated API 33+ Predictive Back registration helper. */
    private static final class Api33Back {
        static Object register(Activity activity) {
            OnBackInvokedCallback callback = new OnBackInvokedCallback() {
                @Override
                public void onBackInvoked() {
                    FormaSurfaceView.nativeOnBackInvoked();
                }
            };
            activity.getOnBackInvokedDispatcher().registerOnBackInvokedCallback(
                    OnBackInvokedDispatcher.PRIORITY_DEFAULT, callback);
            return callback;
        }

        static void unregister(Activity activity, Object token) {
            if (token instanceof OnBackInvokedCallback) {
                activity.getOnBackInvokedDispatcher()
                        .unregisterOnBackInvokedCallback((OnBackInvokedCallback) token);
            }
        }
    }
}
