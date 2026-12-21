package dev.gpui.mobile;

import android.app.NativeActivity;
import android.content.pm.PackageManager;
import android.os.Bundle;
import android.text.Editable;
import android.text.InputType;
import android.text.Selection;
import android.text.TextWatcher;
import android.view.KeyEvent;
import android.view.View;
import android.view.ViewGroup;
import android.view.accessibility.AccessibilityManager;
import android.view.inputmethod.BaseInputConnection;
import android.view.inputmethod.EditorInfo;
import android.view.inputmethod.InputConnection;
import android.view.inputmethod.InputConnectionWrapper;
import android.view.inputmethod.InputMethodManager;
import android.widget.EditText;

/** NativeActivity with a UI-thread InputConnection for multistage IMEs. */
public class GpuiInputActivity extends NativeActivity {
    private InputProxy input;

    /**
     * Tells Rust whether an accessibility client (a screen reader, or UiAutomation, which
     * is what {@code uiautomator dump} and Appium use) is connected. AccessKit's Android
     * adapter never learns that one left, and GPUI rebuilds its whole accessibility tree on
     * every frame until told otherwise, so Rust stops building it when this says false.
     * AccessibilityManager's enabled state is true while a service or UiAutomation is bound.
     */
    private final AccessibilityManager.AccessibilityStateChangeListener a11yListener =
            enabled -> nativeA11yClients(enabled);

    @Override protected void onCreate(Bundle state) {
        // NativeActivity's dlopen alone does not register JNI native methods.
        try {
            String library = getPackageManager().getActivityInfo(getComponentName(),
                    PackageManager.GET_META_DATA).metaData.getString("android.app.lib_name");
            if (library != null) System.loadLibrary(library);
        } catch (PackageManager.NameNotFoundException error) {
            throw new IllegalStateException(error);
        }
        super.onCreate(state);
        AccessibilityManager manager = (AccessibilityManager) getSystemService(ACCESSIBILITY_SERVICE);
        if (manager != null) manager.addAccessibilityStateChangeListener(a11yListener);
    }

    @Override protected void onDestroy() {
        AccessibilityManager manager = (AccessibilityManager) getSystemService(ACCESSIBILITY_SERVICE);
        if (manager != null) manager.removeAccessibilityStateChangeListener(a11yListener);
        super.onDestroy();
    }

    /**
     * The leaf view NativeActivity draws its surface into: Rust attaches the accessibility
     * adapter (AccessKit) to it, so assistive technology and UiAutomator see GPUI's node
     * tree under it. The content is a stack of wrappers over that view, and the soft-keyboard
     * proxy is added after it, so child 0 is always the way down.
     */
    public View gpuiA11yHost() {
        View view = findViewById(android.R.id.content);
        while (view instanceof ViewGroup && ((ViewGroup) view).getChildCount() > 0) {
            view = ((ViewGroup) view).getChildAt(0);
        }
        return view;
    }

    public void gpuiShowKeyboard(int keyboardType, long session) {
        runOnUiThread(() -> {
            if (input == null) {
                input = new InputProxy();
                input.setAlpha(0f);
                input.setPadding(0, 0, 0, 0);
                addContentView(input, new ViewGroup.LayoutParams(1, 1));
            }
            input.reset(session);
            int type = InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_FLAG_MULTI_LINE;
            switch (keyboardType) {
                case 1: type = InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_EMAIL_ADDRESS; break;
                case 2: type = InputType.TYPE_CLASS_PHONE; break;
                case 3: type = InputType.TYPE_CLASS_NUMBER; break;
                case 4: type = InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_URI; break;
                case 5: type = InputType.TYPE_CLASS_NUMBER | InputType.TYPE_NUMBER_FLAG_DECIMAL; break;
            }
            input.setInputType(type);
            input.setImeOptions(EditorInfo.IME_FLAG_NO_EXTRACT_UI);
            input.requestFocus();
            InputMethodManager imm = (InputMethodManager) getSystemService(INPUT_METHOD_SERVICE);
            imm.restartInput(input);
            imm.showSoftInput(input, InputMethodManager.SHOW_IMPLICIT);
        });
    }

    /** Edits a field whose whole text lives in the proxy. Changes report kind 5, Enter kind 6. */
    public void gpuiEditText(int keyboardType, long session, String text, int start, int end) {
        runOnUiThread(() -> {
            if (input == null) {
                input = new InputProxy();
                input.setAlpha(0f);
                input.setPadding(0, 0, 0, 0);
                addContentView(input, new ViewGroup.LayoutParams(1, 1));
            }
            input.reset(session);
            int type = InputType.TYPE_CLASS_TEXT;
            if (keyboardType == 1) type |= InputType.TYPE_TEXT_VARIATION_EMAIL_ADDRESS;
            if (keyboardType == 4) type |= InputType.TYPE_TEXT_VARIATION_URI;
            input.setInputType(type);
            input.setImeOptions(EditorInfo.IME_ACTION_DONE | EditorInfo.IME_FLAG_NO_EXTRACT_UI);
            input.mirror(text, start, end);
            input.requestFocus();
            InputMethodManager imm = (InputMethodManager) getSystemService(INPUT_METHOD_SERVICE);
            imm.restartInput(input);
            imm.showSoftInput(input, InputMethodManager.SHOW_IMPLICIT);
        });
    }

    /** Sets the edited text and selection. */
    public void gpuiSyncEdit(long session, String text, int start, int end) {
        runOnUiThread(() -> {
            if (input == null || input.session != session || !input.mirror) return;
            boolean changed = !input.getText().toString().equals(text);
            input.mirror(text, start, end);
            if (changed) {
                ((InputMethodManager) getSystemService(INPUT_METHOD_SERVICE)).restartInput(input);
            }
        });
    }

    public void gpuiHideKeyboard(long session) {
        runOnUiThread(() -> {
            if (input == null) return;
            input.reset(session);
            InputMethodManager imm = (InputMethodManager) getSystemService(INPUT_METHOD_SERVICE);
            imm.hideSoftInputFromWindow(input.getWindowToken(), 0);
            input.clearFocus();
        });
    }

    public void gpuiResetComposition(long session) {
        runOnUiThread(() -> {
            if (input == null) return;
            input.reset(session);
            ((InputMethodManager) getSystemService(INPUT_METHOD_SERVICE)).restartInput(input);
        });
    }

    private final class InputProxy extends EditText {
        private long session;
        private int depth;
        private boolean marked;
        /** Holds the field's whole text (gpuiEditText). */
        private boolean mirror;

        InputProxy() {
            super(GpuiInputActivity.this);
            addTextChangedListener(new TextWatcher() {
                public void beforeTextChanged(CharSequence s, int start, int count, int after) {}
                public void onTextChanged(CharSequence s, int start, int before, int count) {}
                public void afterTextChanged(Editable text) {
                    // Hardware keyboards edit the widget directly, outside its
                    // InputConnection. IME mutations are batched by depth below.
                    if (depth == 0) { depth++; endEdit(); }
                }
            });
        }

        void mirror(String text, int start, int end) {
            depth++;
            mirror = true;
            if (!getText().toString().equals(text)) setText(text);
            int len = getText().length();
            setSelection(Math.max(0, Math.min(start, len)), Math.max(0, Math.min(end, len)));
            depth--;
        }

        private void report() {
            Editable text = getText();
            nativeIme(session, 5, text.toString(),
                    Math.max(0, Selection.getSelectionStart(text)),
                    Math.max(0, Selection.getSelectionEnd(text)));
        }

        @Override protected void onSelectionChanged(int start, int end) {
            super.onSelectionChanged(start, end);
            if (mirror && depth == 0) report();
        }

        /** Arrow and delete keys, from the IME or a hardware keyboard. */
        boolean editKey(KeyEvent event) {
            int code = event.getKeyCode();
            boolean move = code == KeyEvent.KEYCODE_DPAD_LEFT || code == KeyEvent.KEYCODE_DPAD_RIGHT
                    || code == KeyEvent.KEYCODE_MOVE_HOME || code == KeyEvent.KEYCODE_MOVE_END
                    || code == KeyEvent.KEYCODE_DPAD_UP || code == KeyEvent.KEYCODE_DPAD_DOWN;
            boolean delete = code == KeyEvent.KEYCODE_DEL || code == KeyEvent.KEYCODE_FORWARD_DEL;
            if (!move && !delete) return false;
            if (event.getAction() != KeyEvent.ACTION_DOWN) return true;
            Editable t = getText();
            int len = t.length();
            int start = Math.max(0, Selection.getSelectionStart(t));
            int end = Math.max(0, Selection.getSelectionEnd(t));
            int lo = Math.min(start, end), hi = Math.max(start, end);
            if (delete) {
                depth++;
                if (lo != hi) {
                    t.delete(lo, hi);
                } else if (code == KeyEvent.KEYCODE_DEL && lo > 0) {
                    t.delete(lo - Character.charCount(Character.codePointBefore(t, lo)), lo);
                } else if (code == KeyEvent.KEYCODE_FORWARD_DEL && lo < len) {
                    t.delete(lo, lo + Character.charCount(Character.codePointAt(t, lo)));
                }
                endEdit();
                return true;
            }
            boolean shift = event.isShiftPressed();
            int pos = end;
            switch (code) {
                case KeyEvent.KEYCODE_DPAD_LEFT:
                    if (!shift && lo != hi) pos = lo;
                    else pos = pos > 0 ? pos - Character.charCount(Character.codePointBefore(t, pos)) : 0;
                    break;
                case KeyEvent.KEYCODE_DPAD_RIGHT:
                    if (!shift && lo != hi) pos = hi;
                    else pos = pos < len ? pos + Character.charCount(Character.codePointAt(t, pos)) : len;
                    break;
                case KeyEvent.KEYCODE_MOVE_HOME:
                case KeyEvent.KEYCODE_DPAD_UP:
                    pos = 0;
                    break;
                default:
                    pos = len;
            }
            if (shift) setSelection(start, pos);
            else setSelection(pos);
            return true;
        }

        @Override public boolean onKeyDown(int code, KeyEvent event) {
            if (mirror && (code == KeyEvent.KEYCODE_ENTER || code == KeyEvent.KEYCODE_NUMPAD_ENTER)) {
                nativeIme(session, 6, "", 0, 0);
                return true;
            }
            if (mirror && editKey(event)) return true;
            if (code == KeyEvent.KEYCODE_DEL && getText().length() == 0 && !marked && !mirror) {
                nativeIme(session, 3, "", 1, 0);
                return true;
            }
            return super.onKeyDown(code, event);
        }

        void reset(long nextSession) {
            depth++;
            getText().clear();
            marked = false;
            mirror = false;
            session = nextSession;
            depth = 0;
        }

        private void endEdit() {
            if (--depth != 0) return;
            if (mirror) {
                report();
                return;
            }
            Editable text = getText();
            boolean composing = BaseInputConnection.getComposingSpanStart(text) >= 0;
            if (composing || marked || text.length() > 0) {
                nativeIme(session, composing ? 0 : 1, text.toString(),
                        Math.max(0, Selection.getSelectionStart(text)),
                        Math.max(0, Selection.getSelectionEnd(text)));
                marked = composing;
                if (!composing) {
                    depth++;
                    text.clear();
                    depth--;
                }
            }
        }

        @Override public boolean onKeyPreIme(int code, KeyEvent event) {
            if (code == KeyEvent.KEYCODE_BACK && event.getAction() == KeyEvent.ACTION_UP) {
                nativeIme(session, 4, "", 0, 0);
            }
            return super.onKeyPreIme(code, event);
        }

        @Override public InputConnection onCreateInputConnection(EditorInfo info) {
            InputConnection connection = super.onCreateInputConnection(info);
            if (connection == null) return null;
            final long connectionSession = session;
            return new InputConnectionWrapper(connection, false) {
                @Override public boolean beginBatchEdit() {
                    if (connectionSession != session) return false;
                    depth++;
                    return super.beginBatchEdit();
                }
                @Override public boolean endBatchEdit() {
                    if (connectionSession != session) return false;
                    boolean result = super.endBatchEdit();
                    if (depth > 0) endEdit();
                    return result;
                }
                @Override public boolean setComposingText(CharSequence text, int cursor) {
                    if (connectionSession != session) return false;
                    depth++;
                    try { return super.setComposingText(text, cursor); }
                    finally { endEdit(); }
                }
                @Override public boolean setComposingRegion(int start, int end) {
                    if (connectionSession != session) return false;
                    depth++;
                    try { return super.setComposingRegion(start, end); }
                    finally { endEdit(); }
                }
                @Override public boolean finishComposingText() {
                    if (connectionSession != session) return false;
                    depth++;
                    try { return super.finishComposingText(); }
                    finally { endEdit(); }
                }
                @Override public boolean commitText(CharSequence text, int cursor) {
                    if (connectionSession != session) return false;
                    depth++;
                    try { return super.commitText(text, cursor); }
                    finally { endEdit(); }
                }
                @Override public boolean setSelection(int start, int end) {
                    if (connectionSession != session) return false;
                    depth++;
                    try { return super.setSelection(start, end); }
                    finally { endEdit(); }
                }
                @Override public boolean deleteSurroundingText(int before, int after) {
                    if (connectionSession != session) return false;
                    if (getText().length() == 0 && !marked && !mirror) {
                        nativeIme(session, 2, "", before, after);
                        return true;
                    }
                    depth++;
                    try { return super.deleteSurroundingText(before, after); }
                    finally { endEdit(); }
                }
                @Override public boolean deleteSurroundingTextInCodePoints(int before, int after) {
                    if (connectionSession != session) return false;
                    if (getText().length() == 0 && !marked && !mirror) {
                        nativeIme(session, 3, "", before, after);
                        return true;
                    }
                    depth++;
                    try { return super.deleteSurroundingTextInCodePoints(before, after); }
                    finally { endEdit(); }
                }
                @Override public boolean sendKeyEvent(KeyEvent event) {
                    if (connectionSession != session) return false;
                    if (mirror) {
                        if (event.getKeyCode() == KeyEvent.KEYCODE_ENTER) {
                            if (event.getAction() == KeyEvent.ACTION_DOWN) {
                                finishComposingText();
                                nativeIme(session, 6, "", 0, 0);
                            }
                            return true;
                        }
                        // Space-bar cursor drag arrives as arrow keys.
                        if (editKey(event)) return true;
                        return super.sendKeyEvent(event);
                    }
                    if (event.getKeyCode() == KeyEvent.KEYCODE_DEL) {
                        if (event.getAction() == KeyEvent.ACTION_DOWN) deleteSurroundingText(1, 0);
                        return true;
                    }
                    if (event.getKeyCode() == KeyEvent.KEYCODE_ENTER) {
                        if (event.getAction() == KeyEvent.ACTION_DOWN) {
                            // Keep the word being typed: commit it before the newline.
                            finishComposingText();
                            commitText("\n", 1);
                        }
                        return true;
                    }
                    return super.sendKeyEvent(event);
                }
                @Override public boolean performEditorAction(int action) {
                    if (connectionSession != session) return false;
                    if (mirror) {
                        finishComposingText();
                        nativeIme(session, 6, "", 0, 0);
                        return true;
                    }
                    if (action == EditorInfo.IME_ACTION_DONE) {
                        finishComposingText();
                        nativeIme(session, 4, "", 0, 0);
                        return true;
                    }
                    finishComposingText();
                    return commitText("\n", 1);
                }
            };
        }
    }

    private static native void nativeIme(long session, int kind, String text, int start, int end);

    private static native void nativeA11yClients(boolean connected);
}
