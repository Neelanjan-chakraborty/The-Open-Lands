package com.theopenlands.game;

import android.app.AlertDialog;
import android.text.InputFilter;
import android.view.View;
import android.view.WindowManager;
import android.widget.EditText;

import com.google.androidgamesdk.GameActivity;

public class MainActivity extends GameActivity {
    static {
        System.loadLibrary("the_open_lands");
    }

    @Override
    public void onWindowFocusChanged(boolean hasFocus) {
        super.onWindowFocusChanged(hasFocus);

        if (hasFocus) {
            hideSystemUi();
        }
    }

    /**
     * Ask for a line of text in a native dialog (the soft keyboard of a GameActivity is unreliable). The result
     * goes back to the game through {@link #nativeTextResult}.
     */
    public void showTextPrompt(final String title, final String initial, final int maxLength) {
        runOnUiThread(() -> {
            final EditText input = new EditText(this);
            input.setSingleLine(true);
            input.setText(initial);
            input.setSelection(initial.length());
            input.setFilters(new InputFilter[] {new InputFilter.LengthFilter(maxLength)});
            final AlertDialog dialog = new AlertDialog.Builder(this)
                    .setTitle(title)
                    .setView(input)
                    .setPositiveButton(android.R.string.ok,
                            (d, w) -> nativeTextResult(input.getText().toString(), true))
                    .setNegativeButton(android.R.string.cancel, (d, w) -> nativeTextResult("", false))
                    .setOnCancelListener(d -> nativeTextResult("", false))
                    .create();
            dialog.getWindow().setSoftInputMode(WindowManager.LayoutParams.SOFT_INPUT_STATE_VISIBLE);
            dialog.show();
            input.requestFocus();
        });
    }

    private static native void nativeTextResult(String text, boolean ok);

    private void hideSystemUi() {
        View decorView = getWindow().getDecorView();
        decorView.setSystemUiVisibility(
                View.SYSTEM_UI_FLAG_IMMERSIVE_STICKY
                        | View.SYSTEM_UI_FLAG_LAYOUT_STABLE
                        | View.SYSTEM_UI_FLAG_LAYOUT_HIDE_NAVIGATION
                        | View.SYSTEM_UI_FLAG_LAYOUT_FULLSCREEN
                        | View.SYSTEM_UI_FLAG_HIDE_NAVIGATION
                        | View.SYSTEM_UI_FLAG_FULLSCREEN
        );
    }
}
