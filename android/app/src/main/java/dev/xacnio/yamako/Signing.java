package dev.xacnio.yamako;

import android.content.Context;
import android.net.Uri;
import android.util.Log;

import org.json.JSONObject;

import java.io.File;
import java.io.FileOutputStream;
import java.io.InputStream;
import java.io.OutputStream;
import java.security.KeyStore;
import java.security.MessageDigest;
import java.security.cert.Certificate;
import java.security.cert.X509Certificate;
import java.util.Collections;

import app.morphe.patcher.apk.ApkSigner;
import app.morphe.patcher.apk.ApkUtils;

/**
 * The keystore patched APKs are signed with. Importing Morphe Manager's
 * keystore (Settings → Signing key → Export there) makes our builds install
 * as updates over apps Morphe patched, and the other way round.
 */
final class Signing {
    private static final String TAG = "Yamako";

    /** Alias/password pairs keystores from Morphe-family managers use. */
    private static final String[][] KNOWN = {
            {"Morphe", "Morphe"},
            {"Yamako", "Yamako"},
            {"ReVanced Key", "ReVanced"},
            {"ReVanced", "ReVanced"},
            {"alias", "ReVanced"},
    };

    private Signing() {}

    /**
     * Copies the picked file next to `target`, finds credentials that open
     * it, and only then replaces `target` (the old one is kept as .bak).
     */
    static JSONObject importFrom(Context ctx, Uri uri, File target) {
        File staged = new File(target.getParentFile(), target.getName() + ".import");
        try {
            try (InputStream in = ctx.getContentResolver().openInputStream(uri);
                 OutputStream out = new FileOutputStream(staged)) {
                if (in == null) throw new IllegalStateException("Couldn't open the file");
                byte[] buf = new byte[16384];
                int n;
                while ((n = in.read(buf)) > 0) out.write(buf, 0, n);
            }
            for (String[] c : KNOWN) {
                String alias = resolve(staged, c[0], c[1]);
                if (alias == null) continue;
                if (target.exists()) {
                    File bak = new File(target.getParentFile(), target.getName() + ".bak");
                    //noinspection ResultOfMethodCallIgnored
                    bak.delete();
                    //noinspection ResultOfMethodCallIgnored
                    target.renameTo(bak);
                }
                if (!staged.renameTo(target)) throw new IllegalStateException("Couldn't save the keystore");
                JSONObject info = info(target, alias, c[1]);
                info.put("type", "keystoreImported");
                info.put("alias", alias);
                info.put("password", c[1]);
                return info;
            }
            return Events.of("keystoreImported", "error",
                    "This keystore doesn't open with Morphe's default alias and password. "
                            + "Export it again from Morphe (Settings → Signing key → Export).");
        } catch (Exception e) {
            Log.e(TAG, "keystore import failed", e);
            return Events.of("keystoreImported", "error", "Import failed: " + e.getMessage());
        } finally {
            //noinspection ResultOfMethodCallIgnored
            staged.delete();
        }
    }

    /** The alias in `file` holding a key `password` opens (case-insensitive), or null. */
    private static String resolve(File file, String alias, String password) {
        try {
            KeyStore ks = ApkUtils.INSTANCE.readKeyStore(new ApkUtils.KeyStoreDetails(file, null, alias, password));
            String found = ks.containsAlias(alias) ? alias : null;
            if (found == null) {
                for (String a : Collections.list(ks.aliases())) {
                    if (a.equalsIgnoreCase(alias)) found = a;
                }
            }
            if (found == null) return null;
            ApkSigner.INSTANCE.readPrivateKeyCertificatePair(ks, found, password);
            return found;
        } catch (Throwable t) {
            return null;
        }
    }

    /** {sha256, createdAt} of the signing key, or {} when there is none yet. */
    static JSONObject info(File file, String alias, String password) {
        JSONObject o = new JSONObject();
        if (!file.exists()) return o;
        try {
            KeyStore ks = ApkUtils.INSTANCE.readKeyStore(new ApkUtils.KeyStoreDetails(file, null, alias, password));
            Certificate c = ks.getCertificate(alias);
            if (c == null) return o;
            o.put("sha256", sha256(c.getEncoded()));
            if (c instanceof X509Certificate) o.put("createdAt", ((X509Certificate) c).getNotBefore().getTime());
        } catch (Throwable t) {
            Log.e(TAG, "reading the signing key failed", t);
        }
        return o;
    }

    private static String sha256(byte[] data) throws Exception {
        byte[] d = MessageDigest.getInstance("SHA-256").digest(data);
        StringBuilder sb = new StringBuilder();
        for (byte b : d) sb.append(String.format("%02x", b));
        return sb.toString();
    }
}
