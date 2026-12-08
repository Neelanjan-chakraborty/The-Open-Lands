package com.theopenlands.game;

import android.app.AlertDialog;
import android.os.Bundle;
import com.google.android.gms.games.GamesSignInClient;
import com.google.android.gms.games.PlayGames;
import com.google.android.gms.games.PlayGamesSdk;
import android.content.Intent;
import android.net.Uri;
import androidx.core.content.FileProvider;
import java.io.File;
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
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        PlayGamesSdk.initialize(this);
    }

    /**
     * Sign in to Google Play Games (asking for the account if needed) and get a server auth code for the web
     * client; the game's server turns it into the player's Google id. The answer goes back through
     * {@link #nativeGoogleResult}: the code, or a short reason when it failed.
     */
    public void googleSignIn(final String webClientId) {
        runOnUiThread(() -> {
            final GamesSignInClient client = PlayGames.getGamesSignInClient(this);
            client.isAuthenticated().addOnCompleteListener(auth -> {
                final boolean signedIn = auth.isSuccessful() && auth.getResult().isAuthenticated();
                if (signedIn) {
                    requestGoogleCode(client, webClientId);
                } else {
                    client.signIn().addOnCompleteListener(done -> {
                        if (done.isSuccessful() && done.getResult().isAuthenticated()) {
                            requestGoogleCode(client, webClientId);
                        } else {
                            nativeGoogleResult("Google sign-in was cancelled", false);
                        }
                    });
                }
            });
        });
    }

    private void requestGoogleCode(GamesSignInClient client, String webClientId) {
        client.requestServerSideAccess(webClientId, false).addOnCompleteListener(task -> {
            if (task.isSuccessful() && task.getResult() != null) {
                nativeGoogleResult(task.getResult(), true);
            } else {
                nativeGoogleResult("Google did not give a sign-in code", false);
            }
        });
    }

    private static native void nativeGoogleResult(String codeOrReason, boolean ok);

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

    /** Open the share sheet with a PNG (through the FileProvider) and a line of text. */
    public void shareImage(final String path, final String text) {
        runOnUiThread(() -> {
            try {
                Uri uri = FileProvider.getUriForFile(this, getPackageName() + ".fileprovider", new File(path));
                Intent send = new Intent(Intent.ACTION_SEND);
                send.setType("image/png");
                send.putExtra(Intent.EXTRA_STREAM, uri);
                send.putExtra(Intent.EXTRA_TEXT, text);
                send.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION);
                startActivity(Intent.createChooser(send, "Share your profile"));
            } catch (Exception e) {
                // nothing to do: the game already told the player the card was saved
            }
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
