package dev.xacnio.yamako;

import android.annotation.SuppressLint;
import android.app.Activity;
import android.os.Bundle;
import android.view.Gravity;
import android.view.ViewGroup;
import android.webkit.CookieManager;
import android.webkit.URLUtil;
import android.webkit.WebSettings;
import android.webkit.WebView;
import android.webkit.WebViewClient;
import android.widget.Button;
import android.widget.LinearLayout;
import android.widget.TextView;

import org.json.JSONArray;
import org.json.JSONObject;

import java.io.File;
import java.io.FileOutputStream;
import java.io.InputStream;
import java.net.HttpURLConnection;
import java.net.URL;
import java.util.Locale;

/**
 * Downloads an original APK from a site that needs a real browser:
 * APKMirror (Cloudflare) and APKCube (a button to press). The page opens in
 * a WebView; on APKMirror a small script walks build page → download button
 * → final link by itself, and the user can always tap through by hand. The
 * file the page hands to the browser is caught and downloaded here with the
 * page's cookies, then Rust checks its signature before patching.
 *
 * <p>Request (JSON extra "request"): id, url, dir, name (file name without
 * extension), store, title, abis. Reports "webDownload" events: state =
 * progress (done, total) | done (path) | failed (error) | cancelled.
 */
public class WebDownloadActivity extends Activity {
    private static final int BG = 0xff0e1014, TEXT = 0xffeef0f5, SUBTEXT = 0xffa8adbb, ACCENT = 0xff8fb2ff;

    private WebView web;
    private String id;
    private boolean started;

    @SuppressLint("SetJavaScriptEnabled")
    @Override
    protected void onCreate(Bundle state) {
        super.onCreate(state);
        JSONObject req;
        try {
            req = new JSONObject(getIntent().getStringExtra("request"));
        } catch (Exception e) {
            finish();
            return;
        }
        id = req.optString("id");
        final String store = req.optString("store");
        final String dir = req.optString("dir");
        final String name = req.optString("name");
        final String script = "apkmirror".equals(store) ? apkMirrorScript(req.optJSONArray("abis")) : null;

        LinearLayout root = new LinearLayout(this);
        root.setOrientation(LinearLayout.VERTICAL);
        root.setBackgroundColor(BG);
        getWindow().setStatusBarColor(BG);
        getWindow().setNavigationBarColor(BG);
        root.setFitsSystemWindows(true);

        int pad = (int) (12 * getResources().getDisplayMetrics().density);
        LinearLayout bar = new LinearLayout(this);
        bar.setGravity(Gravity.CENTER_VERTICAL);
        bar.setPadding(pad, pad / 2, pad, 0);
        TextView title = new TextView(this);
        title.setText(req.optString("title", "Download"));
        title.setTextSize(18);
        title.setTextColor(TEXT);
        bar.addView(title, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1));
        Button cancel = new Button(this, null, android.R.attr.borderlessButtonStyle);
        cancel.setText("Cancel");
        cancel.setTextColor(ACCENT);
        cancel.setOnClickListener(v -> finish());
        bar.addView(cancel);
        root.addView(bar);

        TextView hint = new TextView(this);
        hint.setText(script != null
                ? "Finding the download. If the site shows a check, complete it; you can also tap the download button yourself."
                : "Tap the site's download button. Yamako catches the file and checks it before patching.");
        hint.setTextSize(13);
        hint.setTextColor(SUBTEXT);
        hint.setPadding(pad, 0, pad, pad / 2);
        root.addView(hint);

        web = new WebView(this);
        web.setBackgroundColor(BG);
        WebSettings s = web.getSettings();
        if (android.os.Build.VERSION.SDK_INT >= 33) {
            s.setAlgorithmicDarkeningAllowed(true);
        } else if (android.os.Build.VERSION.SDK_INT >= 29) {
            s.setForceDark(WebSettings.FORCE_DARK_ON);
        }
        s.setJavaScriptEnabled(true);
        s.setDomStorageEnabled(true);
        s.setLoadWithOverviewMode(true);
        s.setUseWideViewPort(true);
        s.setSupportMultipleWindows(false);
        s.setJavaScriptCanOpenWindowsAutomatically(false);
        // Look like Chrome rather than an embedded WebView.
        s.setUserAgentString(s.getUserAgentString().replace("; wv", "").replace(" Version/4.0", ""));
        CookieManager.getInstance().setAcceptCookie(true);
        CookieManager.getInstance().setAcceptThirdPartyCookies(web, true);
        web.setWebViewClient(new WebViewClient() {
            @Override
            public void onPageFinished(WebView view, String url) {
                if (script != null) view.evaluateJavascript(script, null);
            }
        });
        web.setDownloadListener((url, userAgent, disposition, mime, length) -> {
            if (started) return;
            started = true;
            String file = URLUtil.guessFileName(url, disposition, mime);
            String ext = extension(file);
            File dest = new File(dir, name + "." + ext);
            String referer = web.getUrl();
            String cookies = CookieManager.getInstance().getCookie(url);
            final String reqId = id;
            new Thread(() -> download(reqId, url, userAgent, referer, cookies, dest), "web-download").start();
            finish();
        });
        root.addView(web, new LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, 0, 1));
        setContentView(root);
        web.loadUrl(req.optString("url"));
    }

    private static String extension(String file) {
        String f = file == null ? "" : file.toLowerCase(Locale.ROOT);
        for (String e : new String[]{"apkm", "apks", "xapk"}) {
            if (f.endsWith("." + e)) return e;
        }
        return "apk";
    }

    private static void download(String id, String url, String ua, String referer, String cookies, File dest) {
        File part = new File(dest.getPath() + ".part");
        try {
            //noinspection ResultOfMethodCallIgnored
            dest.getParentFile().mkdirs();
            HttpURLConnection c = null;
            String current = url;
            for (int hop = 0; hop < 6; hop++) {
                c = (HttpURLConnection) new URL(current).openConnection();
                c.setInstanceFollowRedirects(false);
                c.setConnectTimeout(20000);
                c.setReadTimeout(60000);
                if (ua != null) c.setRequestProperty("User-Agent", ua);
                if (referer != null) c.setRequestProperty("Referer", referer);
                String ck = CookieManager.getInstance().getCookie(current);
                if (ck == null) ck = cookies;
                if (ck != null) c.setRequestProperty("Cookie", ck);
                int code = c.getResponseCode();
                if (code >= 300 && code < 400 && c.getHeaderField("Location") != null) {
                    current = new URL(new URL(current), c.getHeaderField("Location")).toString();
                    c.disconnect();
                    continue;
                }
                if (code != 200) throw new Exception("HTTP " + code);
                break;
            }
            long total = c.getContentLengthLong();
            long done = 0, lastReport = 0;
            try (InputStream in = c.getInputStream(); FileOutputStream out = new FileOutputStream(part)) {
                byte[] buf = new byte[64 * 1024];
                int n;
                boolean first = true;
                while ((n = in.read(buf)) > 0) {
                    if (first) {
                        first = false;
                        if (n < 2 || buf[0] != 'P' || buf[1] != 'K') {
                            throw new Exception("The site sent a web page instead of an APK");
                        }
                    }
                    out.write(buf, 0, n);
                    done += n;
                    long now = System.currentTimeMillis();
                    if (now - lastReport > 250) {
                        lastReport = now;
                        Events.send(Events.of("webDownload", "id", id, "state", "progress", "done", done, "total", Math.max(total, 0)));
                    }
                }
            }
            if (done == 0) throw new Exception("The site sent an empty file");
            if (dest.exists()) //noinspection ResultOfMethodCallIgnored
                dest.delete();
            if (!part.renameTo(dest)) throw new Exception("Couldn't save the file");
            Events.send(Events.of("webDownload", "id", id, "state", "done", "path", dest.getPath()));
        } catch (Exception e) {
            //noinspection ResultOfMethodCallIgnored
            part.delete();
            Events.send(Events.of("webDownload", "id", id, "state", "failed", "error", String.valueOf(e.getMessage())));
        }
    }

    /** Walks APKMirror to the file: build table → variant → key page → file. */
    private static String apkMirrorScript(JSONArray abis) {
        return "(function(){if(window.__ymk)return;window.__ymk=1;var ABIS=" + (abis == null ? "[]" : abis.toString()) + ";"
                + "function go(h){if(!h||window.__ymkGo===h)return;window.__ymkGo=h;location.href=h;}"
                + "function step(){"
                + "['#onetrust-accept-btn-handler','.fc-cta-consent','#accept-btn','.cky-btn-accept'].forEach(function(s){var e=document.querySelector(s);if(e)try{e.click()}catch(x){}});"
                + "var dl=document.querySelector('#download-link');if(dl&&dl.href){go(dl.href);return;}"
                + "var fin=document.querySelector('a[href*=\"/wp-content/themes/APKMirror/download.php\"]');if(fin){go(fin.href);return;}"
                + "var btn=document.querySelector('a.downloadButton');if(btn&&btn.href){go(btn.href);return;}"
                + "if(/-release\\/?$/.test(location.pathname)){var best=null,bs=0;"
                + "[].slice.call(document.querySelectorAll('.table-row')).forEach(function(r){"
                + "var a=r.querySelector('a[href*=\"-android-apk\"]');if(!a)return;var t=(r.innerText||'').toLowerCase();"
                + "var sc=0;for(var i=0;i<ABIS.length;i++){if(t.indexOf(ABIS[i])>=0)sc=Math.max(sc,10-i*2);}"
                + "if(t.indexOf('universal')>=0||t.indexOf('noarch')>=0)sc=Math.max(sc,6);if(!sc)return;"
                + "if(!/apkm-download|apks-download/.test(a.href)&&t.indexOf('bundle')<0)sc+=3;if(t.indexOf('nodpi')>=0)sc+=1;"
                + "if(sc>bs){bs=sc;best=a.href;}});if(best)go(best);}"
                + "}step();setInterval(step,1500);})();";
    }

    @Override
    public void onBackPressed() {
        if (web != null && web.canGoBack()) web.goBack();
        else super.onBackPressed();
    }

    @Override
    protected void onDestroy() {
        if (!started && id != null) Events.send(Events.of("webDownload", "id", id, "state", "cancelled"));
        if (web != null) web.destroy();
        super.onDestroy();
    }
}
