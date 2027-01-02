package com.formaui.e2e;

import android.content.Context;
import android.graphics.Matrix;
import android.os.Bundle;
import android.view.KeyEvent;
import android.view.View;
import android.view.inputmethod.BaseInputConnection;
import android.view.inputmethod.CursorAnchorInfo;
import android.view.inputmethod.EditorInfo;
import android.view.inputmethod.ExtractedText;
import android.view.inputmethod.ExtractedTextRequest;
import android.view.inputmethod.InputConnection;
import android.view.inputmethod.InputMethodManager;

/**
 * Empty-buffer-safe API 24+ {@link android.view.inputmethod.InputConnection} backed by a bounded
 * UTF-16 buffer. Uses {@code long} intermediate arithmetic and surrogate-pair snapping so extreme
 * IME indices ({@link Integer#MIN_VALUE}, {@link Integer#MAX_VALUE}, empty buffer) never trap or
 * leave lone surrogates.
 */
final class FormaInputConnection extends BaseInputConnection {
    static final int MAX_BUFFER_UTF16 = 65_536;
    private static final int IME_PHASE_UPDATED = 1;
    private static final int IME_PHASE_ENDED = 2;

    private final View hostView;
    private final StringBuilder buffer = new StringBuilder();
    private int selStart;
    private int selEnd;
    private int compStart = -1;
    private int compEnd = -1;
    private int batchDepth;
    private boolean cursorUpdatesMonitor;
    private boolean hasCaretRect;
    private float caretX;
    private float caretY;
    private float caretLineTop;
    private float caretLineBottom;

    FormaInputConnection(View targetView, EditorInfo outAttrs) {
        super(targetView, true);
        this.hostView = targetView;
        if (outAttrs != null) {
            outAttrs.initialSelStart = 0;
            outAttrs.initialSelEnd = 0;
        }
    }

    /** Show the soft keyboard for the bound host view via {@link InputMethodManager}. */
    boolean showSoftInput() {
        InputMethodManager imm = resolveImm();
        if (imm == null || hostView == null) {
            return false;
        }
        try {
            return imm.showSoftInput(hostView, InputMethodManager.SHOW_IMPLICIT);
        } catch (RuntimeException ignored) {
            return false;
        }
    }

    /** Publish current selection, composing span, screen-offset matrix, and last real caret rect. */
    void updateCursorAnchorInfo() {
        publishCursorAnchorInfo();
    }

    /** Clear cached caret metrics on blur so subsequent cursor updates omit insertion marker. */
    void clearCaretRect() {
        this.hasCaretRect = false;
    }

    /** Record real caret metrics and publish selection, composing span, and screen-offset matrix. */
    void updateCursorAnchorInfo(float x, float y, float lineTop, float lineBottom) {
        if (!Float.isFinite(x)
                || !Float.isFinite(y)
                || !Float.isFinite(lineTop)
                || !Float.isFinite(lineBottom)) {
            return;
        }
        float safeBottom = Math.max(lineTop, lineBottom);
        float safeBaseline = Math.max(lineTop, Math.min(y, safeBottom));
        this.caretX = x;
        this.caretY = safeBaseline;
        this.caretLineTop = lineTop;
        this.caretLineBottom = safeBottom;
        this.hasCaretRect = true;
        publishCursorAnchorInfo();
    }

    private void publishCursorAnchorInfo() {
        InputMethodManager imm = resolveImm();
        if (imm == null || hostView == null) {
            return;
        }
        CursorAnchorInfo.Builder builder = new CursorAnchorInfo.Builder();
        builder.setSelectionRange(selStart, selEnd);
        if (compStart >= 0 && compEnd > compStart && compEnd <= buffer.length()) {
            builder.setComposingText(compStart, buffer.substring(compStart, compEnd));
        }
        Matrix screenMatrix = new Matrix(hostView.getMatrix());
        int[] screenLoc = new int[2];
        hostView.getLocationOnScreen(screenLoc);
        // Replace translation with screen coordinates so view translationX/Y is not double-counted.
        float[] vals = new float[9];
        screenMatrix.getValues(vals);
        vals[Matrix.MTRANS_X] = screenLoc[0];
        vals[Matrix.MTRANS_Y] = screenLoc[1];
        screenMatrix.setValues(vals);
        builder.setMatrix(screenMatrix);
        if (hasCaretRect) {
            builder.setInsertionMarkerLocation(
                    caretX,
                    caretLineTop,
                    caretY,
                    caretLineBottom,
                    CursorAnchorInfo.FLAG_HAS_VISIBLE_REGION);
        }
        try {
            imm.updateCursorAnchorInfo(hostView, builder.build());
        } catch (RuntimeException ignored) {
        }
    }

    private InputMethodManager resolveImm() {
        if (hostView == null) {
            return null;
        }
        Context ctx = hostView.getContext();
        if (ctx == null) {
            return null;
        }
        Object svc = ctx.getSystemService(Context.INPUT_METHOD_SERVICE);
        return svc instanceof InputMethodManager ? (InputMethodManager) svc : null;
    }

    @Override
    public boolean requestCursorUpdates(int cursorUpdateMode) {
        cursorUpdatesMonitor = (cursorUpdateMode & InputConnection.CURSOR_UPDATE_MONITOR) != 0;
        if ((cursorUpdateMode & InputConnection.CURSOR_UPDATE_IMMEDIATE) != 0) {
            updateCursorAnchorInfo();
        }
        return true;
    }

    static int snapBackward(CharSequence cs, int index) {
        int len = cs.length();
        int idx = Math.max(0, Math.min(index, len));
        if (idx > 0
                && idx < len
                && Character.isLowSurrogate(cs.charAt(idx))
                && Character.isHighSurrogate(cs.charAt(idx - 1))) {
            return idx - 1;
        }
        return idx;
    }

    static int snapForward(CharSequence cs, int index) {
        int len = cs.length();
        int idx = Math.max(0, Math.min(index, len));
        if (idx > 0
                && idx < len
                && Character.isLowSurrogate(cs.charAt(idx))
                && Character.isHighSurrogate(cs.charAt(idx - 1))) {
            return idx + 1;
        }
        return idx;
    }

    static int[] clampRange(CharSequence cs, int start, int end) {
        long len = cs.length();
        int a = (int) Math.max(0L, Math.min((long) start, len));
        int b = (int) Math.max(0L, Math.min((long) end, len));
        int lo = Math.min(a, b);
        int hi = Math.max(a, b);
        return new int[] {snapBackward(cs, lo), snapForward(cs, hi)};
    }

    /** Android {@code InputConnection} relative {@code newCursorPosition} formula using {@code long} math. */
    static int computeNewCursorPos(
            CharSequence cs, int insStart, int insEnd, int newCursorPosition) {
        long raw = newCursorPosition > 0
                ? (long) insEnd + (long) newCursorPosition - 1L
                : (long) insStart + (long) newCursorPosition;
        long clamped = Math.max(0L, Math.min(raw, (long) cs.length()));
        return snapBackward(cs, (int) clamped);
    }

    static int[] deleteSurrounding(
            StringBuilder buf, int selStart, int selEnd, int beforeUtf16, int afterUtf16) {
        int len = buf.length();
        if (len == 0) {
            return new int[] {0, 0};
        }
        long beforeReq = Math.max(0L, (long) beforeUtf16);
        long afterReq = Math.max(0L, (long) afterUtf16);
        int rawStart = (int) Math.max(0L, (long) selStart - beforeReq);
        int delStart = snapBackward(buf, rawStart);
        int rawEnd = (int) Math.min((long) len, (long) selEnd + afterReq);
        int delEnd = snapForward(buf, rawEnd);

        String mid = buf.substring(selStart, selEnd);
        int midLen = mid.length();
        buf.replace(delStart, delEnd, mid);
        return new int[] {delStart, delStart + midLen};
    }

    private int[] replaceRange(int lo, int hi, String insert) {
        int[] clamped = clampRange(buffer, lo, hi);
        int start = clamped[0];
        int end = clamped[1];
        int existingKept = buffer.length() - (end - start);
        int room = Math.max(0, MAX_BUFFER_UTF16 - existingKept);
        String bounded = truncateUtf16(insert, room);
        buffer.replace(start, end, bounded);
        return new int[] {start, start + bounded.length()};
    }

    private static String truncateUtf16(String input, int maxUnits) {
        if (input.length() <= maxUnits) {
            return input;
        }
        return input.substring(0, snapBackward(input, maxUnits));
    }

    @Override
    public CharSequence getTextBeforeCursor(int n, int flags) {
        if (n <= 0 || buffer.length() == 0 || selStart == 0) {
            return "";
        }
        int rawLo = (int) Math.max(0L, (long) selStart - (long) n);
        int lo = snapBackward(buffer, rawLo);
        return buffer.substring(lo, selStart);
    }

    @Override
    public CharSequence getTextAfterCursor(int n, int flags) {
        int len = buffer.length();
        if (n <= 0 || len == 0 || selEnd >= len) {
            return "";
        }
        int rawHi = (int) Math.min((long) len, (long) selEnd + (long) n);
        int hi = snapForward(buffer, rawHi);
        return buffer.substring(selEnd, hi);
    }

    @Override
    public CharSequence getSelectedText(int flags) {
        if (selStart >= selEnd || buffer.length() == 0) {
            return null;
        }
        return buffer.substring(selStart, selEnd);
    }

    @Override
    public boolean setSelection(int start, int end) {
        int[] clamped = clampRange(buffer, start, end);
        selStart = clamped[0];
        selEnd = clamped[1];
        FormaSurfaceView.nativeOnSetSelection(selStart, selEnd);
        if (cursorUpdatesMonitor) {
            updateCursorAnchorInfo();
        }
        return true;
    }

    @Override
    public boolean setComposingRegion(int start, int end) {
        int[] clamped = clampRange(buffer, start, end);
        if (clamped[0] < clamped[1]) {
            compStart = clamped[0];
            compEnd = clamped[1];
            FormaSurfaceView.nativeOnSetComposingRegion(compStart, compEnd);
        } else {
            compStart = -1;
            compEnd = -1;
            FormaSurfaceView.nativeOnSetComposingRegion(0, 0);
        }
        return true;
    }

    @Override
    public boolean setComposingText(CharSequence text, int newCursorPosition) {
        String incoming = text == null ? "" : text.toString();
        int lo = compStart >= 0 ? compStart : selStart;
        int hi = compEnd >= 0 ? compEnd : selEnd;
        int[] inserted = replaceRange(lo, hi, incoming);
        if (inserted[0] < inserted[1]) {
            compStart = inserted[0];
            compEnd = inserted[1];
        } else {
            compStart = -1;
            compEnd = -1;
        }
        int cursor = computeNewCursorPos(buffer, inserted[0], inserted[1], newCursorPosition);
        selStart = cursor;
        selEnd = cursor;
        FormaSurfaceView.nativeOnComposition(IME_PHASE_UPDATED, incoming);
        FormaSurfaceView.nativeOnSetSelection(selStart, selEnd);
        if (cursorUpdatesMonitor) {
            updateCursorAnchorInfo();
        }
        return true;
    }

    @Override
    public boolean commitText(CharSequence text, int newCursorPosition) {
        String incoming = text == null ? "" : text.toString();
        int lo = compStart >= 0 ? compStart : selStart;
        int hi = compEnd >= 0 ? compEnd : selEnd;
        int[] inserted = replaceRange(lo, hi, incoming);
        compStart = -1;
        compEnd = -1;
        int cursor = computeNewCursorPos(buffer, inserted[0], inserted[1], newCursorPosition);
        selStart = cursor;
        selEnd = cursor;
        FormaSurfaceView.nativeOnTextInput(incoming);
        FormaSurfaceView.nativeOnSetSelection(selStart, selEnd);
        if (cursorUpdatesMonitor) {
            updateCursorAnchorInfo();
        }
        return true;
    }

    @Override
    public boolean finishComposingText() {
        if (compStart >= 0 && compEnd > compStart && compEnd <= buffer.length()) {
            String active = buffer.substring(compStart, compEnd);
            selStart = compEnd;
            selEnd = compEnd;
            compStart = -1;
            compEnd = -1;
            if (!active.isEmpty()) {
                FormaSurfaceView.nativeOnComposition(IME_PHASE_ENDED, active);
                FormaSurfaceView.nativeOnSetSelection(selStart, selEnd);
                if (cursorUpdatesMonitor) {
                    updateCursorAnchorInfo();
                }
            }
        } else {
            compStart = -1;
            compEnd = -1;
        }
        return true;
    }

    @Override
    public boolean deleteSurroundingText(int beforeLength, int afterLength) {
        int safeBefore = Math.max(0, beforeLength);
        int safeAfter = Math.max(0, afterLength);
        int oldLen = buffer.length();
        int oldSelStart = selStart;
        int[] nextSel = deleteSurrounding(buffer, selStart, selEnd, safeBefore, safeAfter);
        int deletedBefore = Math.max(0, oldSelStart - nextSel[0]);
        int totalDeleted = Math.max(0, oldLen - buffer.length());
        int deletedAfter = Math.max(0, totalDeleted - deletedBefore);
        selStart = nextSel[0];
        selEnd = nextSel[1];
        compStart = -1;
        compEnd = -1;
        FormaSurfaceView.nativeOnDeleteSurrounding(deletedBefore, deletedAfter);
        if (cursorUpdatesMonitor) {
            updateCursorAnchorInfo();
        }
        return true;
    }

    @Override
    public boolean deleteSurroundingTextInCodePoints(int beforeLength, int afterLength) {
        if (buffer.length() == 0) {
            return true;
        }
        int safeBeforeCp = Math.max(0, beforeLength);
        int safeAfterCp = Math.max(0, afterLength);
        int beforeStart = selStart;
        for (int i = 0; i < safeBeforeCp && beforeStart > 0; i++) {
            beforeStart = Character.offsetByCodePoints(buffer, beforeStart, -1);
        }
        int afterEnd = selEnd;
        for (int i = 0; i < safeAfterCp && afterEnd < buffer.length(); i++) {
            afterEnd = Character.offsetByCodePoints(buffer, afterEnd, 1);
        }
        return deleteSurroundingText(selStart - beforeStart, afterEnd - selEnd);
    }

    @Override
    public ExtractedText getExtractedText(ExtractedTextRequest request, int flags) {
        ExtractedText out = new ExtractedText();
        out.text = buffer.toString();
        out.startOffset = 0;
        out.selectionStart = selStart;
        out.selectionEnd = selEnd;
        return out;
    }

    @Override
    public int getCursorCapsMode(int reqModes) {
        return 0;
    }

    @Override
    public boolean beginBatchEdit() {
        batchDepth++;
        return true;
    }

    @Override
    public boolean endBatchEdit() {
        if (batchDepth > 0) {
            batchDepth--;
        }
        return batchDepth > 0;
    }

    @Override
    public boolean performEditorAction(int editorAction) {
        FormaSurfaceView.nativeOnEditorAction(editorAction);
        return true;
    }

    @Override
    public boolean performPrivateCommand(String action, Bundle data) {
        return false;
    }

    @Override
    public boolean sendKeyEvent(KeyEvent event) {
        if (event != null
                && event.getAction() == KeyEvent.ACTION_DOWN
                && event.getKeyCode() == KeyEvent.KEYCODE_DEL) {
            if (selStart < selEnd) {
                int[] next = replaceRange(selStart, selEnd, "");
                selStart = next[0];
                selEnd = next[0];
                compStart = -1;
                compEnd = -1;
            } else if (selStart > 0 && buffer.length() > 0) {
                int prev = Character.offsetByCodePoints(buffer, selStart, -1);
                buffer.delete(prev, selStart);
                selStart = prev;
                selEnd = prev;
                compStart = -1;
                compEnd = -1;
            }
        }
        return super.sendKeyEvent(event);
    }
}
