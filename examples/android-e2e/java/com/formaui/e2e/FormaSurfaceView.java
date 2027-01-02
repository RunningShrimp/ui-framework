package com.formaui.e2e;

import android.app.Activity;
import android.content.ClipData;
import android.content.ClipDescription;
import android.graphics.Rect;
import java.util.ArrayList;
import android.os.Bundle;
import android.text.InputType;
import android.view.DragEvent;
import android.view.KeyEvent;
import android.view.MotionEvent;
import android.view.Surface;
import android.view.SurfaceHolder;
import android.view.SurfaceView;
import android.view.View;
import android.view.accessibility.AccessibilityNodeInfo;
import android.view.accessibility.AccessibilityNodeProvider;
import android.view.inputmethod.EditorInfo;
import android.view.inputmethod.InputConnection;
import android.widget.FrameLayout;

/**
 * FormaUI {@link SurfaceView} bridge forwarding surface lifecycle, touch, key, IME,
 * and TalkBack virtual accessibility nodes to the Rust cdylib over JNI.
 */
public final class FormaSurfaceView extends SurfaceView implements SurfaceHolder.Callback {
    private static final int AX_FLAG_FOCUSED = 1 << 0;
    private static final int AX_FLAG_DISABLED = 1 << 1;
    private static final int AX_FLAG_CHECKED = 1 << 2;
    private static final int AX_FLAG_SELECTED = 1 << 4;
    private static final int MAX_MOTION_POINTERS = 32;
    private static final int MOTION_ACTION_HOVER = 4;

    static {
        System.loadLibrary("forma_android_e2e");
    }

    private Activity hostActivity;
    private FrameLayout hybridContainer;
    private boolean hybridBridgeAttached;
    private final AccessibilityNodeProvider axProvider;
    private FormaInputConnection activeInputConnection;
    private boolean imeActive;
    private final float[] caretScratch = new float[4];
    private float[] lastCaretRect;

    public FormaSurfaceView(Activity hostActivity) {
        super(hostActivity);
        this.hostActivity = hostActivity;
        this.axProvider = new FormaAxProvider();
        nativeInit();
        getHolder().addCallback(this);
        setFocusable(true);
        setFocusableInTouchMode(true);
        setImportantForAccessibility(IMPORTANT_FOR_ACCESSIBILITY_YES);
        setOnDragListener(new OnDragListener() {
            @Override
            public boolean onDrag(View v, DragEvent event) {
                if (event == null) {
                    return false;
                }
                int action = event.getAction();
                switch (action) {
                    case DragEvent.ACTION_DRAG_STARTED:
                    case DragEvent.ACTION_DRAG_ENTERED: {
                        String[] enterItems = extractMimeTypes(event.getClipDescription());
                        nativeOnDragDrop(0, event.getX(), event.getY(), null, null, enterItems);
                        return true;
                    }
                    case DragEvent.ACTION_DRAG_LOCATION:
                        nativeOnDragDrop(1, event.getX(), event.getY(), null, null, null);
                        return true;
                    case DragEvent.ACTION_DROP: {
                        ClipData clip = event.getClipData();
                        if (clip == null) {
                            return false;
                        }
                        FormaActivity.ExtractedClip data = FormaActivity.extractClipData(clip);
                        nativeOnDragDrop(
                                2, event.getX(), event.getY(), data.plainText, data.html, data.uris);
                        return true;
                    }
                    case DragEvent.ACTION_DRAG_EXITED:
                    case DragEvent.ACTION_DRAG_ENDED:
                        nativeOnDragDrop(3, event.getX(), event.getY(), null, null, null);
                        return true;
                    default:
                        return false;
                }
            }
        });
    }

    void attachHybridContainer(FrameLayout container) {
        this.hybridContainer = container;
        if (!hybridBridgeAttached && container != null) {
            hybridBridgeAttached = true;
            nativeSetHybridBridgeAttached(true);
        }
    }

    void detachHost() {
        if (hybridBridgeAttached) {
            hybridBridgeAttached = false;
            nativeSetHybridBridgeAttached(false);
        }
        hybridContainer = null;
        hostActivity = null;
        activeInputConnection = null;
        imeActive = false;
        lastCaretRect = null;
    }

    boolean onVsync(long frameTimeNanos) {
        boolean keepRunning = nativeTick(frameTimeNanos);
        applyPendingHybridOps();
        syncImeCursorAndVisibility();
        if (hostActivity instanceof FormaActivity) {
            ((FormaActivity) hostActivity).applyClipboardOps();
        }
        return keepRunning;
    }

    private void syncImeCursorAndVisibility() {
        boolean hasCaret = nativeReadImeCursorRect(caretScratch);
        if (!hasCaret) {
            imeActive = false;
            lastCaretRect = null;
            if (activeInputConnection != null) {
                activeInputConnection.clearCaretRect();
            }
            return;
        }
        if (activeInputConnection == null) {
            return;
        }
        if (!imeActive) {
            imeActive = true;
            activeInputConnection.showSoftInput();
        }
        boolean changed = lastCaretRect == null
                || lastCaretRect[0] != caretScratch[0]
                || lastCaretRect[1] != caretScratch[1]
                || lastCaretRect[2] != caretScratch[2]
                || lastCaretRect[3] != caretScratch[3];
        if (changed) {
            if (lastCaretRect == null) {
                lastCaretRect = new float[4];
            }
            System.arraycopy(caretScratch, 0, lastCaretRect, 0, 4);
            activeInputConnection.updateCursorAnchorInfo(
                    caretScratch[0], caretScratch[1], caretScratch[2], caretScratch[3]);
        }
    }

    void applyPendingHybridOps() {
        if (hybridContainer == null || !(hostActivity instanceof FormaActivity)) {
            return;
        }
        String[] ops = nativeDrainHybridOps();
        if (ops == null || ops.length == 0) {
            return;
        }
        FormaActivity activity = (FormaActivity) hostActivity;
        for (String row : ops) {
            if (row == null || row.isEmpty()) {
                continue;
            }
            String[] parts = row.split("\t");
            if (parts.length < 2) {
                continue;
            }
            long id;
            try {
                // API 24+ safe: Rust caps NativeViewId.index <= i32::MAX so bit 63 stays 0.
                id = Long.parseLong(parts[1]);
            } catch (NumberFormatException ignored) {
                continue;
            }
            if (id <= 0L) {
                continue;
            }
            try {
                String tag = parts[0];
                if ("C".equals(tag) && parts.length == 10) {
                    int kind = Integer.parseInt(parts[2]);
                    float x = Float.parseFloat(parts[3]);
                    float y = Float.parseFloat(parts[4]);
                    float w = Float.parseFloat(parts[5]);
                    float h = Float.parseFloat(parts[6]);
                    float r = Float.parseFloat(parts[7]);
                    int z = Integer.parseInt(parts[8]);
                    boolean hidden = Integer.parseInt(parts[9]) != 0;
                    activity.createHybridView(id, kind, x, y, w, h, r, z, hidden);
                } else if ("U".equals(tag) && parts.length == 9) {
                    float x = Float.parseFloat(parts[2]);
                    float y = Float.parseFloat(parts[3]);
                    float w = Float.parseFloat(parts[4]);
                    float h = Float.parseFloat(parts[5]);
                    float r = Float.parseFloat(parts[6]);
                    int z = Integer.parseInt(parts[7]);
                    boolean hidden = Integer.parseInt(parts[8]) != 0;
                    activity.updateHybridView(id, x, y, w, h, r, z, hidden);
                } else if ("D".equals(tag) && parts.length == 2) {
                    activity.destroyHybridView(id);
                }
            } catch (NumberFormatException ignored) {
            }
        }
    }

    @Override
    public void surfaceCreated(SurfaceHolder holder) {
        Surface surface = holder.getSurface();
        if (surface != null && surface.isValid()) {
            nativeOnSurfaceCreated(surface);
        }
    }

    @Override
    public void surfaceChanged(SurfaceHolder holder, int format, int width, int height) {
        Surface surface = holder.getSurface();
        if (surface != null && surface.isValid() && width > 0 && height > 0) {
            nativeOnSurfaceChanged(surface, width, height);
        }
    }

    @Override
    public void surfaceDestroyed(SurfaceHolder holder) {
        nativeOnSurfaceDestroyed();
        applyPendingHybridOps();
    }

    @Override
    public boolean onTouchEvent(MotionEvent event) {
        if (event == null) {
            return false;
        }
        int total = event.getPointerCount();
        if (total <= 0) {
            return false;
        }
        int action = event.getActionMasked();
        switch (action) {
            case MotionEvent.ACTION_DOWN:
            case MotionEvent.ACTION_POINTER_DOWN: {
                int idx = event.getActionIndex();
                return dispatchMotionPointers(event, 0, idx, 1, false);
            }
            case MotionEvent.ACTION_MOVE:
                return dispatchMotionPointers(
                        event, 1, 0, Math.min(total, MAX_MOTION_POINTERS), false);
            case MotionEvent.ACTION_UP:
            case MotionEvent.ACTION_POINTER_UP: {
                int idx = event.getActionIndex();
                boolean dispatched = dispatchMotionPointers(event, 2, idx, 1, false);
                if (dispatched && action == MotionEvent.ACTION_UP) {
                    performClick();
                }
                return dispatched;
            }
            case MotionEvent.ACTION_CANCEL:
                return dispatchMotionPointers(
                        event, 3, 0, Math.min(total, MAX_MOTION_POINTERS), false);
            default:
                return super.onTouchEvent(event);
        }
    }

    @Override
    public boolean onGenericMotionEvent(MotionEvent event) {
        if (event == null) {
            return false;
        }
        int action = event.getActionMasked();
        if (action == MotionEvent.ACTION_SCROLL) {
            float hScroll = event.getAxisValue(MotionEvent.AXIS_HSCROLL);
            float vScroll = event.getAxisValue(MotionEvent.AXIS_VSCROLL);
            if (!Float.isFinite(hScroll)
                    || !Float.isFinite(vScroll)
                    || (hScroll == 0.0f && vScroll == 0.0f)) {
                return false;
            }
            nativeOnScroll(event.getX(), event.getY(), hScroll, vScroll, event.getMetaState());
            return true;
        }
        if (action == MotionEvent.ACTION_HOVER_ENTER
                || action == MotionEvent.ACTION_HOVER_MOVE
                // ACTION_HOVER_EXIT maps to MOTION_ACTION_HOVER (PointerMove) because
                // forma_kernel::EventType does not include PointerLeave in Wave 51 (frozen per SPEC-V6-04 §5).
                || action == MotionEvent.ACTION_HOVER_EXIT) {
            int total = event.getPointerCount();
            if (total <= 0) {
                return false;
            }
            return dispatchMotionPointers(
                    event, MOTION_ACTION_HOVER, 0, Math.min(total, MAX_MOTION_POINTERS), true);
        }
        return super.onGenericMotionEvent(event);
    }

    private boolean dispatchMotionPointers(
            MotionEvent event, int kind, int startIdx, int count, boolean hover) {
        int total = event.getPointerCount();
        if (count <= 0 || startIdx < 0 || count > MAX_MOTION_POINTERS || startIdx + count > total) {
            return false;
        }
        int[] pointerIds = new int[count];
        int[] toolTypes = new int[count];
        float[] xs = new float[count];
        float[] ys = new float[count];
        float[] pressures = new float[count];
        float[] tilts = new float[count];
        float[] orientations = new float[count];
        for (int i = 0; i < count; i++) {
            int pIdx = startIdx + i;
            pointerIds[i] = event.getPointerId(pIdx);
            toolTypes[i] = event.getToolType(pIdx);
            xs[i] = event.getX(pIdx);
            ys[i] = event.getY(pIdx);
            pressures[i] = hover ? 0.0f : event.getPressure(pIdx);
            tilts[i] = event.getAxisValue(MotionEvent.AXIS_TILT, pIdx);
            orientations[i] = event.getAxisValue(MotionEvent.AXIS_ORIENTATION, pIdx);
        }
        nativeOnMotion(
                kind,
                pointerIds,
                toolTypes,
                xs,
                ys,
                pressures,
                tilts,
                orientations,
                event.getMetaState());
        return true;
    }

    @Override
    public boolean performClick() {
        return super.performClick();
    }

    @Override
    public boolean onKeyDown(int keyCode, KeyEvent event) {
        boolean shift = event != null && event.isShiftPressed();
        if (nativeOnKey(keyCode, shift, true)) {
            return true;
        }
        if (event != null
                && keyCode != KeyEvent.KEYCODE_BACK
                && !event.isCtrlPressed()
                && !event.isAltPressed()
                && !event.isMetaPressed()) {
            int ch = event.getUnicodeChar();
            if (ch != 0 && Character.isValidCodePoint(ch) && !Character.isISOControl(ch)) {
                nativeOnTextInput(new String(Character.toChars(ch)));
                return true;
            }
        }
        return super.onKeyDown(keyCode, event);
    }

    @Override
    public boolean onKeyUp(int keyCode, KeyEvent event) {
        boolean shift = event != null && event.isShiftPressed();
        return nativeOnKey(keyCode, shift, false) || super.onKeyUp(keyCode, event);
    }

    @Override
    public boolean onCheckIsTextEditor() {
        return true;
    }

    @Override
    public InputConnection onCreateInputConnection(EditorInfo outAttrs) {
        outAttrs.inputType = InputType.TYPE_CLASS_TEXT;
        outAttrs.imeOptions = EditorInfo.IME_FLAG_NO_EXTRACT_UI;
        FormaInputConnection conn = new FormaInputConnection(this, outAttrs);
        this.activeInputConnection = conn;
        this.imeActive = false;
        this.lastCaretRect = null;
        return conn;
    }

    @Override
    public AccessibilityNodeProvider getAccessibilityNodeProvider() {
        return axProvider;
    }

    private static String roleToClassName(int role) {
        switch (role) {
            case 0:
                return "android.widget.Button";
            case 1:
                return "android.widget.EditText";
            case 2:
                return "android.widget.Switch";
            case 3:
                return "android.widget.CheckBox";
            case 4:
                return "android.widget.RadioButton";
            case 6:
                return "android.widget.SeekBar";
            case 10:
                return "android.widget.ImageView";
            case 11:
            case 12:
                return "android.widget.TextView";
            default:
                return "android.view.View";
        }
    }

    private final class FormaAxProvider extends AccessibilityNodeProvider {
        @Override
        @SuppressWarnings("deprecation")
        public AccessibilityNodeInfo createAccessibilityNodeInfo(int virtualViewId) {
            String[] rows = nativeGetAxNodes();
            if (rows == null) {
                rows = new String[0];
            }
            int[] screenLoc = new int[2];
            getLocationOnScreen(screenLoc);
            String packageName = hostActivity != null ? hostActivity.getPackageName() : "com.formaui.e2e";

            if (virtualViewId == HOST_VIEW_ID) {
                AccessibilityNodeInfo root = AccessibilityNodeInfo.obtain(FormaSurfaceView.this);
                if (root == null) {
                    return null;
                }
                FormaSurfaceView.this.onInitializeAccessibilityNodeInfo(root);
                root.setClassName(FormaSurfaceView.class.getName());
                root.setPackageName(packageName);
                Rect parentRect = new Rect(0, 0, getWidth(), getHeight());
                root.setBoundsInParent(parentRect);
                Rect screenRect = new Rect(
                        screenLoc[0], screenLoc[1],
                        screenLoc[0] + getWidth(), screenLoc[1] + getHeight());
                root.setBoundsInScreen(screenRect);
                for (String row : rows) {
                    int id = parseId(row);
                    if (id >= 0) {
                        root.addChild(FormaSurfaceView.this, id);
                    }
                }
                return root;
            }

            for (String row : rows) {
                if (row == null) {
                    continue;
                }
                String[] parts = row.split("\t", 11);
                if (parts.length < 8) {
                    continue;
                }
                int id;
                int role;
                int left;
                int top;
                int right;
                int bottom;
                int flags;
                try {
                    id = Integer.parseInt(parts[0]);
                    if (id != virtualViewId) {
                        continue;
                    }
                    role = Integer.parseInt(parts[1]);
                    left = Integer.parseInt(parts[2]);
                    top = Integer.parseInt(parts[3]);
                    right = Integer.parseInt(parts[4]);
                    bottom = Integer.parseInt(parts[5]);
                    flags = Integer.parseInt(parts[6]);
                } catch (NumberFormatException ignored) {
                    continue;
                }
                String name = parts[7];
                AccessibilityNodeInfo node =
                        AccessibilityNodeInfo.obtain(FormaSurfaceView.this, virtualViewId);
                if (node == null) {
                    return null;
                }
                node.setParent(FormaSurfaceView.this);
                node.setPackageName(packageName);
                node.setClassName(roleToClassName(role));
                node.setText(name);
                node.setContentDescription(name);
                node.setBoundsInParent(new Rect(left, top, right, bottom));
                node.setBoundsInScreen(new Rect(
                        screenLoc[0] + left,
                        screenLoc[1] + top,
                        screenLoc[0] + right,
                        screenLoc[1] + bottom));
                node.setEnabled((flags & AX_FLAG_DISABLED) == 0);
                node.setFocused((flags & AX_FLAG_FOCUSED) != 0);
                node.setSelected((flags & AX_FLAG_SELECTED) != 0);
                boolean checkable = role == 2 || role == 3 || role == 4;
                node.setCheckable(checkable);
                if (checkable) {
                    node.setChecked((flags & AX_FLAG_CHECKED) != 0);
                }
                node.setClickable(true);
                node.setVisibleToUser(true);
                if (parts.length >= 9) {
                    try {
                        int live = Integer.parseInt(parts[8]);
                        if (live >= 0 && live <= 2) {
                            node.setLiveRegion(live);
                        }
                    } catch (NumberFormatException ignored) {
                    }
                }
                if (parts.length >= 10 && !parts[9].isEmpty()) {
                    node.getExtras().putString("forma_relations", parts[9]);
                    for (String pair : parts[9].split(",")) {
                        String[] kv = pair.split(":", 2);
                        if (kv.length == 2 && "2".equals(kv[0])) {
                            try {
                                node.setLabeledBy(FormaSurfaceView.this, Integer.parseInt(kv[1]));
                            } catch (NumberFormatException ignored) {
                            }
                        }
                    }
                }
                if (parts.length >= 11 && !parts[10].isEmpty()) {
                    node.getExtras().putString("forma_agent_actions", parts[10]);
                }
                node.addAction(AccessibilityNodeInfo.ACTION_CLICK);
                node.addAction(AccessibilityNodeInfo.ACTION_ACCESSIBILITY_FOCUS);
                return node;
            }
            return null;
        }

        @Override
        public boolean performAction(int virtualViewId, int action, Bundle arguments) {
            if (virtualViewId == HOST_VIEW_ID) {
                return FormaSurfaceView.this.performAccessibilityAction(action, arguments);
            }
            return nativePerformAxAction(virtualViewId, action);
        }

        private int parseId(String row) {
            if (row == null) {
                return -1;
            }
            int tab = row.indexOf('\t');
            if (tab <= 0) {
                return -1;
            }
            try {
                return Integer.parseInt(row.substring(0, tab));
            } catch (NumberFormatException ignored) {
                return -1;
            }
        }
    }

    private static String[] extractMimeTypes(ClipDescription desc) {
        if (desc == null || desc.getMimeTypeCount() <= 0) {
            return null;
        }
        int limit = Math.min(desc.getMimeTypeCount(), FormaActivity.MAX_CLIPBOARD_FILE_URIS);
        ArrayList<String> mimes = new ArrayList<>(limit);
        for (int i = 0; i < limit; i++) {
            String mime = desc.getMimeType(i);
            if (mime != null && !mime.isEmpty()) {
                mimes.add(mime);
            }
        }
        return mimes.isEmpty() ? null : mimes.toArray(new String[0]);
    }

    private static native void nativeInit();
    private static native void nativeOnSurfaceCreated(Surface surface);
    private static native void nativeOnSurfaceChanged(Surface surface, int width, int height);
    private static native void nativeOnSurfaceDestroyed();
    private static native boolean nativeTick(long frameTimeNanos);
    private static native void nativeOnTouch(int kind, float x, float y);
    static native void nativeOnMotion(
            int action,
            int[] pointerIds,
            int[] toolTypes,
            float[] xs,
            float[] ys,
            float[] pressures,
            float[] tilts,
            float[] orientations,
            int metaState);
    static native void nativeOnScroll(
            float x, float y, float hScroll, float vScroll, int metaState);
    private static native boolean nativeOnKey(int keycode, boolean shift, boolean pressed);
    static native void nativeOnTextInput(String text);
    static native void nativeOnComposition(int phase, String text);
    static native void nativeOnSetComposingRegion(int startUtf16, int endUtf16);
    static native void nativeOnDeleteSurrounding(int beforeUtf16, int afterUtf16);
    static native void nativeOnSetSelection(int startUtf16, int endUtf16);
    static native void nativeOnEditorAction(int actionId);
    private static native boolean nativeReadImeCursorRect(float[] out4);
    static native void nativeOnClipboardSnapshot(String plainText, String html, String[] uris);
    static native String[] nativeDrainClipboardOps();
    private static native void nativeOnDragDrop(
            int kind, float rawX, float rawY, String plainText, String html, String[] uris);
    static native void nativeOnSafeArea(float top, float right, float bottom, float left);
    static native void nativeOnFoldPosture(
            boolean isFoldable,
            int state,
            float x,
            float y,
            float width,
            float height);

    /** Pure-SDK entry point for hosts forwarding AndroidX {@code FoldingFeature} posture data. */
    public static void dispatchFoldPosture(
            boolean isFoldable,
            int state,
            float x,
            float y,
            float width,
            float height) {
        nativeOnFoldPosture(isFoldable, state, x, y, width, height);
    }
    static native void nativeOnDisplayDensity(float density);
    static native void nativeOnBackInvoked();
    static native void nativeOnEnvironment(
            boolean isDark,
            boolean highContrast,
            boolean reducedMotion,
            boolean hasAccent,
            int accentArgb);
    private static native String[] nativeGetAxNodes();
    private static native boolean nativePerformAxAction(int virtualViewId, int action);
    private static native void nativeSetHybridBridgeAttached(boolean attached);
    private static native String[] nativeDrainHybridOps();
    static native void nativeShutdown();
}
