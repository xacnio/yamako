package dev.xacnio.yamako;

import android.annotation.SuppressLint;
import android.app.Activity;
import android.os.Bundle;
import android.view.Gravity;
import android.view.ViewGroup;
import android.webkit.CookieManager;
import android.webkit.WebSettings;
import android.webkit.WebView;
import android.webkit.WebViewClient;
import android.widget.Button;
import android.widget.LinearLayout;
import android.widget.TextView;

/**
 * Google account sign-in for Play downloads, the same web flow Aurora Store
 * uses: accounts.google.com/EmbeddedSetup sets an {@code oauth_token} cookie
 * once the user has signed in; Rust trades it (with the email) for an AAS
 * token. The password never passes through the app.
 */
public class GoogleLoginActivity extends Activity {
    private static final String URL = "https://accounts.google.com/EmbeddedSetup";
    private static final String EMAIL_JS =
            "(function(){var e=document.getElementById('profileIdentifier');"
                    + "if(e&&e.innerText)return e.innerText;"
                    + "var d=document.querySelector('[data-email]');"
                    + "return d?d.getAttribute('data-email'):'';})();";

    /** The app's colors (theme.rs BG, TEXT, ACCENT). */
    private static final int BG = 0xff0e1014, TEXT = 0xffeef0f5, ACCENT = 0xff8fb2ff;

    private WebView web;
    private boolean done;

    @SuppressLint("SetJavaScriptEnabled")
    @Override
    protected void onCreate(Bundle state) {
        super.onCreate(state);
        CookieManager cookies = CookieManager.getInstance();
        cookies.removeAllCookies(null);
        cookies.flush();

        LinearLayout root = new LinearLayout(this);
        root.setOrientation(LinearLayout.VERTICAL);
        root.setBackgroundColor(BG);
        getWindow().setStatusBarColor(BG);
        getWindow().setNavigationBarColor(BG);
        root.setFitsSystemWindows(true);

        LinearLayout bar = new LinearLayout(this);
        bar.setGravity(Gravity.CENTER_VERTICAL);
        int pad = (int) (12 * getResources().getDisplayMetrics().density);
        bar.setPadding(pad, pad / 2, pad, pad / 2);
        TextView title = new TextView(this);
        title.setText("Sign in to Google Play");
        title.setTextSize(18);
        title.setTextColor(TEXT);
        bar.addView(title, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1));
        Button cancel = new Button(this, null, android.R.attr.borderlessButtonStyle);
        cancel.setText("Cancel");
        cancel.setTextColor(ACCENT);
        cancel.setOnClickListener(v -> finish());
        bar.addView(cancel);
        root.addView(bar);

        web = new WebView(this);
        // No white flash while the page loads.
        web.setBackgroundColor(BG);
        WebSettings s = web.getSettings();
        // Google's sign-in page has a dark mode: ask for it, and darken
        // anything that has none. API 33+ reads the (dark) theme; older
        // WebViews need force-dark.
        if (android.os.Build.VERSION.SDK_INT >= 33) {
            s.setAlgorithmicDarkeningAllowed(true);
        } else if (android.os.Build.VERSION.SDK_INT >= 29) {
            s.setForceDark(WebSettings.FORCE_DARK_ON);
        }
        s.setJavaScriptEnabled(true);
        s.setDomStorageEnabled(true);
        s.setCacheMode(WebSettings.LOAD_DEFAULT);
        web.setWebViewClient(new WebViewClient() {
            @Override
            public void onPageFinished(WebView view, String url) {
                String token = cookie(CookieManager.getInstance().getCookie(url), "oauth_token");
                if (token == null || done) return;
                view.evaluateJavascript(EMAIL_JS, value -> {
                    if (done) return;
                    String email = value == null ? "" : value.replace("\"", "").trim();
                    if (email.isEmpty() || email.equals("null")) return;
                    done = true;
                    Events.send(Events.of("googleLogin", "email", email, "token", token));
                    finish();
                });
            }
        });
        root.addView(web, new LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, 0, 1));
        setContentView(root);
        web.loadUrl(URL);
    }

    private static String cookie(String all, String name) {
        if (all == null) return null;
        for (String part : all.split(";")) {
            String p = part.trim();
            if (p.startsWith(name + "=")) return p.substring(name.length() + 1);
        }
        return null;
    }

    @Override
    public void onBackPressed() {
        if (web != null && web.canGoBack()) web.goBack();
        else super.onBackPressed();
    }

    @Override
    protected void onDestroy() {
        if (!done) Events.send(Events.of("googleLogin", "cancelled", true));
        CookieManager.getInstance().removeAllCookies(null);
        if (web != null) web.destroy();
        super.onDestroy();
    }
}
