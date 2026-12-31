package com.formaui.e2e;

import android.app.Activity;
import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Context;
import android.content.res.Configuration;
import android.graphics.Insets;
import android.graphics.Outline;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.provider.Settings;
import android.view.Choreographer;
import android.view.SurfaceView;
import android.view.TextureView;
import android.view.View;
import android.view.ViewGroup;
import android.view.ViewOutlineProvider;
import android.view.WindowInsets;
import android.widget.FrameLayout;
import android.window.OnBackInvokedCallback;
import android.window.OnBackInvokedDispatcher;
import java.util.ArrayList;
import java.util.HashMap;
import java.util.Locale;

/**
 * Modern Android host Activity for FormaUI (replaces deprecated NativeActivity).
 *
 * <p>Owns the {@link FormaSurfaceView}, drives VSync ticks via {@link Choreographer},
 * forwards {@link WindowInsets}, Material You / dark mode environment updates, and
 * API 33+ Predictive Back events into Rust over JNI.
 */
public final class FormaActivity extends Activity implements Choreographer.FrameCallback {
    private static final int HYBRID_KIND_SURFACE_VIEW = 0;
    static final int MAX_CLIPBOARD_FILE_URIS = 512;

    private FrameLayout hybridContainer;
    private FormaSurfaceView surfaceView;
    private final HashMap<Long, View> hybridViews = new HashMap<>();
    private final FormaFoldTracker foldTracker = new FormaFoldTracker();
    private ClipboardManager clipboardManager;
    private final ClipboardManager.OnPrimaryClipChangedListener clipChangedListener =
            new ClipboardManager.OnPrimaryClipChangedListener() {
                @Override
                public void onPrimaryClipChanged() {
                    pushClipboardSnapshot();
                }
            };
    private boolean clipListenerRegistered;
    private boolean vsyncRunning;
    private Object backRegistration;

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        hybridContainer = new FrameLayout(this);
        hybridContainer.setClipChildren(true);
        surfaceView = new FormaSurfaceView(this);
        hybridContainer.addView(
                surfaceView,
                new FrameLayout.LayoutParams(
                        ViewGroup.LayoutParams.MATCH_PARENT,
                        ViewGroup.LayoutParams.MATCH_PARENT));
        FormaSurfaceView.nativeOnDisplayDensity(readDisplayDensity());
        // Attach insets listener on the root FrameLayout so child SurfaceView/TextureView
        // siblings cannot swallow or miss WindowInsets dispatches.
        hybridContainer.setOnApplyWindowInsetsListener(new View.OnApplyWindowInsetsListener() {
            @Override
            public WindowInsets onApplyWindowInsets(View view, WindowInsets insets) {
                dispatchSafeArea(insets);
                return view.onApplyWindowInsets(insets);
            }
        });
        setContentView(hybridContainer);
        surfaceView.attachHybridContainer(hybridContainer);
        surfaceView.requestFocus();
        Object cbService = getSystemService(Context.CLIPBOARD_SERVICE);
        if (cbService instanceof ClipboardManager) {
            clipboardManager = (ClipboardManager) cbService;
        }
        dispatchEnvironment(getResources().getConfiguration());
        if (Build.VERSION.SDK_INT >= 33) {
            backRegistration = Api33Back.register(this);
        }
    }

    @Override
    protected void onStart() {
        super.onStart();
        foldTracker.start(this, readDisplayDensity());
    }

    @Override
    protected void onResume() {
        super.onResume();
        if (clipboardManager != null && !clipListenerRegistered) {
            try {
                clipboardManager.addPrimaryClipChangedListener(clipChangedListener);
                clipListenerRegistered = true;
            } catch (RuntimeException ignored) {
                clipListenerRegistered = false;
            }
        }
        if (hybridContainer != null) {
            hybridContainer.requestApplyInsets();
            startVsync();
        } else if (surfaceView != null) {
            surfaceView.requestApplyInsets();
            startVsync();
        }
    }

    @Override
    public void onWindowFocusChanged(boolean hasFocus) {
        super.onWindowFocusChanged(hasFocus);
        if (hasFocus) {
            pushClipboardSnapshot();
            applyClipboardOps();
        }
    }

    @Override
    protected void onPause() {
        if (clipboardManager != null && clipListenerRegistered) {
            try {
                clipboardManager.removePrimaryClipChangedListener(clipChangedListener);
            } catch (RuntimeException ignored) {
            }
            clipListenerRegistered = false;
        }
        stopVsync();
        super.onPause();
    }

    @Override
    protected void onStop() {
        foldTracker.stop();
        super.onStop();
    }

    @Override
    protected void onDestroy() {
        stopVsync();
        foldTracker.stop();
        if (Build.VERSION.SDK_INT >= 33 && backRegistration != null) {
            Api33Back.unregister(this, backRegistration);
            backRegistration = null;
        }
        destroyAllHybridViews();
        if (surfaceView != null) {
            surfaceView.detachHost();
            FormaSurfaceView.nativeShutdown();
            surfaceView = null;
        }
        clipboardManager = null;
        hybridContainer = null;
        super.onDestroy();
    }

    static final class ExtractedClip {
        final String plainText;
        final String html;
        final String[] uris;

        ExtractedClip(String plainText, String html, String[] uris) {
            this.plainText = plainText;
            this.html = html;
            this.uris = uris;
        }
    }

    static ExtractedClip extractClipData(ClipData clip) {
        if (clip == null || clip.getItemCount() == 0) {
            return new ExtractedClip(null, null, null);
        }
        String plain = null;
        String html = null;
        ArrayList<String> uriList = new ArrayList<>();
        int count = Math.min(clip.getItemCount(), MAX_CLIPBOARD_FILE_URIS);
        for (int i = 0; i < count; i++) {
            ClipData.Item item = clip.getItemAt(i);
            if (item == null) {
                continue;
            }
            if (plain == null && item.getText() != null) {
                plain = item.getText().toString();
            }
            if (html == null && item.getHtmlText() != null) {
                html = item.getHtmlText();
            }
            Uri uri = item.getUri();
            if (uri != null && uriList.size() < MAX_CLIPBOARD_FILE_URIS) {
                uriList.add(uri.toString());
            }
        }
        String[] uris = uriList.isEmpty() ? null : uriList.toArray(new String[0]);
        return new ExtractedClip(plain, html, uris);
    }

    static String unescapeWireField(String input) {
        if (input == null) {
            return null;
        }
        StringBuilder out = new StringBuilder(input.length());
        boolean escaped = false;
        for (int i = 0; i < input.length(); i++) {
            char ch = input.charAt(i);
            if (escaped) {
                switch (ch) {
                    case '\\':
                        out.append('\\');
                        break;
                    case 't':
                        out.append('\t');
                        break;
                    case 'n':
                        out.append('\n');
                        break;
                    case 'r':
                        out.append('\r');
                        break;
                    case '0':
                        out.append('\0');
                        break;
                    default:
                        return null;
                }
                escaped = false;
            } else if (ch == '\\') {
                escaped = true;
            } else {
                out.append(ch);
            }
        }
        return escaped ? null : out.toString();
    }

    static boolean isDisallowedDragUri(String uri) {
        return uri != null && uri.trim().toLowerCase(Locale.ROOT).startsWith("file:");
    }

    void pushClipboardSnapshot() {
        if (clipboardManager == null) {
            return;
        }
        try {
            if (!clipboardManager.hasPrimaryClip()) {
                FormaSurfaceView.nativeOnClipboardSnapshot(null, null, null);
                return;
            }
            ExtractedClip data = extractClipData(clipboardManager.getPrimaryClip());
            FormaSurfaceView.nativeOnClipboardSnapshot(data.plainText, data.html, data.uris);
        } catch (RuntimeException ignored) {
            // Android 10+ denies clipboard reads without focus or permission.
        }
    }

    void applyClipboardOps() {
        if (surfaceView == null) {
            return;
        }
        String[] ops = FormaSurfaceView.nativeDrainClipboardOps();
        if (ops == null || ops.length == 0) {
            return;
        }
        for (String row : ops) {
            if (row == null || row.isEmpty()) {
                continue;
            }
            String[] parts = row.split("\t", -1);
            if (parts.length < 6) {
                continue;
            }
            String tag = parts[0];
            if (!"W".equals(tag) && !"D".equals(tag)) {
                continue;
            }
            String plain = null;
            if ("1".equals(parts[1])) {
                plain = unescapeWireField(parts[2]);
                if (plain == null) {
                    continue;
                }
            } else if (!"0".equals(parts[1])) {
                continue;
            }
            String html = null;
            if ("1".equals(parts[3])) {
                html = unescapeWireField(parts[4]);
                if (html == null) {
                    continue;
                }
            } else if (!"0".equals(parts[3])) {
                continue;
            }
            int uriCount;
            try {
                uriCount = Integer.parseInt(parts[5]);
            } catch (NumberFormatException ignored) {
                continue;
            }
            if (uriCount < 0 || uriCount > MAX_CLIPBOARD_FILE_URIS || parts.length != 6 + uriCount) {
                continue;
            }
            String[] uris = new String[uriCount];
            boolean badUri = false;
            for (int i = 0; i < uriCount; i++) {
                String decoded = unescapeWireField(parts[6 + i]);
                if (decoded == null || ("D".equals(tag) && isDisallowedDragUri(decoded))) {
                    badUri = true;
                    break;
                }
                uris[i] = decoded;
            }
            if (badUri) {
                continue;
            }
            ClipData clip = buildClipData(plain, html, uris);
            if ("W".equals(tag)) {
                if (clipboardManager == null) {
                    continue;
                }
                try {
                    if (clip == null || clip.getItemCount() == 0) {
                        clipboardManager.setPrimaryClip(ClipData.newPlainText("", ""));
                    } else {
                        clipboardManager.setPrimaryClip(clip);
                    }
                } catch (RuntimeException ignored) {
                }
            } else if (clip != null && clip.getItemCount() > 0) {
                try {
                    surfaceView.startDragAndDrop(
                            clip,
                            new View.DragShadowBuilder(surfaceView),
                            null,
                            View.DRAG_FLAG_GLOBAL | View.DRAG_FLAG_GLOBAL_URI_READ);
                } catch (RuntimeException ignored) {
                }
            }
        }
    }

    private static ClipData buildClipData(String plain, String html, String[] uris) {
        ClipData clip = null;
        if (html != null) {
            clip = ClipData.newHtmlText("forma", plain == null ? "" : plain, html);
        } else if (plain != null) {
            clip = ClipData.newPlainText("forma", plain);
        }
        for (String rawUri : uris) {
            Uri parsed = Uri.parse(rawUri);
            if (clip == null) {
                clip = ClipData.newRawUri("forma", parsed);
            } else {
                clip.addItem(new ClipData.Item(parsed));
            }
        }
        return clip;
    }

    @Override
    public void onConfigurationChanged(Configuration newConfig) {
        super.onConfigurationChanged(newConfig);
        FormaSurfaceView.nativeOnDisplayDensity(readDisplayDensity());
        dispatchEnvironment(newConfig);
        if (hybridContainer != null) {
            hybridContainer.requestApplyInsets();
        } else if (surfaceView != null) {
            surfaceView.requestApplyInsets();
        }
    }

    /**
     * Create and mount a child native view inside {@code hybridContainer}.
     *
     * <p>Limitation: {@link SurfaceView#setZOrderMediaOverlay(boolean)} only takes effect when
     * invoked prior to window attach (initial creation only), and {@link SurfaceView} renders on
     * a separate SurfaceFlinger layer that ignores {@link FrameLayout} rounded outline clipping.
     * Dynamic Z-ordering and rounded clipping require {@link TextureView} or API 29+
     * {@code ASurfaceTransaction}.
     */
    void createHybridView(
            long id,
            int kind,
            float x,
            float y,
            float width,
            float height,
            float cornerRadius,
            int zOrder,
            boolean hidden) {
        if (hybridContainer == null || id <= 0L) {
            return;
        }
        if (hybridViews.containsKey(id)) {
            destroyHybridView(id);
        }
        View child;
        if (kind == HYBRID_KIND_SURFACE_VIEW) {
            SurfaceView sv = new SurfaceView(this);
            // Initial-only Z placement before addView attaches the SurfaceView to the window.
            sv.setZOrderMediaOverlay(zOrder >= 0);
            child = sv;
        } else {
            TextureView tv = new TextureView(this);
            applyRoundedOutline(tv, cornerRadius);
            tv.setTranslationZ(zOrder);
            child = tv;
        }
        child.setLayoutParams(buildHybridLayoutParams(x, y, width, height));
        child.setVisibility(hidden ? View.GONE : View.VISIBLE);
        hybridContainer.addView(child);
        hybridViews.put(id, child);
    }

    void updateHybridView(
            long id,
            float x,
            float y,
            float width,
            float height,
            float cornerRadius,
            int zOrder,
            boolean hidden) {
        View child = hybridViews.get(id);
        if (child == null) {
            return;
        }
        child.setLayoutParams(buildHybridLayoutParams(x, y, width, height));
        if (child instanceof TextureView) {
            applyRoundedOutline(child, cornerRadius);
            child.setTranslationZ(zOrder);
        }
        // SurfaceView.setZOrderMediaOverlay is initial-only; omit dynamic calls post-attach.
        child.setVisibility(hidden ? View.GONE : View.VISIBLE);
    }

    void destroyHybridView(long id) {
        View child = hybridViews.remove(id);
        if (child != null && hybridContainer != null) {
            hybridContainer.removeView(child);
        }
    }

    void destroyAllHybridViews() {
        ArrayList<View> views = new ArrayList<>(hybridViews.values());
        hybridViews.clear();
        if (hybridContainer != null) {
            for (View child : views) {
                hybridContainer.removeView(child);
            }
        }
    }

    private static FrameLayout.LayoutParams buildHybridLayoutParams(
            float x,
            float y,
            float width,
            float height) {
        int lpW = Float.isFinite(width) ? Math.max(0, Math.round(width)) : 0;
        int lpH = Float.isFinite(height) ? Math.max(0, Math.round(height)) : 0;
        FrameLayout.LayoutParams lp = new FrameLayout.LayoutParams(lpW, lpH);
        lp.leftMargin = Float.isFinite(x) ? Math.round(x) : 0;
        lp.topMargin = Float.isFinite(y) ? Math.round(y) : 0;
        return lp;
    }

    private static void applyRoundedOutline(View view, final float cornerRadius) {
        final float safeRadius = Float.isFinite(cornerRadius) && cornerRadius > 0.0f
                ? cornerRadius
                : 0.0f;
        if (safeRadius <= 0.0f) {
            view.setClipToOutline(false);
            view.setOutlineProvider(ViewOutlineProvider.BACKGROUND);
            view.invalidateOutline();
            return;
        }
        view.setOutlineProvider(new ViewOutlineProvider() {
            @Override
            public void getOutline(View v, Outline outline) {
                outline.setRoundRect(0, 0, v.getWidth(), v.getHeight(), safeRadius);
            }
        });
        view.setClipToOutline(true);
        view.invalidateOutline();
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
