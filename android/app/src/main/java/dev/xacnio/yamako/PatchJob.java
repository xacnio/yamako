package dev.xacnio.yamako;

import android.os.Build;

import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

import java.io.File;
import java.io.FileInputStream;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.util.ArrayList;
import java.util.Collections;
import java.util.HashMap;
import java.util.HashSet;
import java.util.Iterator;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.Map;
import java.util.Set;
import java.util.zip.CRC32;
import java.util.zip.ZipEntry;
import java.util.zip.ZipOutputStream;

import app.morphe.patcher.Patcher;
import app.morphe.patcher.PatcherConfig;
import app.morphe.patcher.apk.ApkMerger;
import app.morphe.patcher.apk.ApkUtils;
import app.morphe.patcher.dex.NoOpDexVerifier;
import app.morphe.patcher.logging.NoOpLogger;
import app.morphe.patcher.patch.AppTarget;
import app.morphe.patcher.patch.Compatibility;
import app.morphe.patcher.patch.Option;
import app.morphe.patcher.patch.Patch;
import app.morphe.patcher.patch.PatchBundleSignature;
import app.morphe.patcher.patch.PatchKt;
import app.morphe.patcher.patch.PatchLoader;
import app.morphe.patcher.patch.PatchResult;
import app.morphe.patcher.patch.PatchUtilsKt;
import kotlin.Unit;
import kotlin.coroutines.Continuation;
import kotlin.coroutines.EmptyCoroutineContext;
import kotlin.jvm.functions.Function2;
import kotlinx.coroutines.BuildersKt;
import kotlinx.coroutines.flow.Flow;
import kotlinx.coroutines.flow.FlowKt;

/**
 * The work done inside the :patcher process. Plain Java over the Kotlin
 * morphe-patcher API; the only coroutine involved is collecting the patch
 * results flow, which {@link #collect} does with runBlocking.
 */
final class PatchJob {
    interface Emitter {
        void emit(JSONObject event);
    }

    private final Emitter out;

    PatchJob(Emitter out) {
        this.out = out;
    }

    private void step(String id, String label) {
        out.emit(Events.of("step", "id", id, "label", label));
    }

    private void log(String level, String msg) {
        out.emit(Events.of("log", "level", level, "msg", msg));
    }

    // ── Loading bundles ─────────────────────────────────────────────────────

    /** Loads the bundle with DexClassLoader, verifying its Morphe signature. */
    private Set<Patch> load(File bundle, String expectedKey) {
        // Android 14+ refuses to load writable dex files.
        //noinspection ResultOfMethodCallIgnored
        bundle.setReadOnly();
        String signer = PatchBundleSignature.INSTANCE.verify(bundle); // throws on a bad signature
        if (expectedKey != null && !expectedKey.isEmpty() && !expectedKey.equals(signer)) {
            throw new SecurityException("Patch bundle is not signed by the expected key");
        }
        if (signer == null) log("warn", "Patch bundle is unsigned");
        File optDir = Build.VERSION.SDK_INT > Build.VERSION_CODES.O ? null : bundle.getParentFile();
        PatchLoader loader = PatchKt.loadPatchesFromDex(Collections.singleton(bundle), optDir);
        Set<Patch> patches = loader.getByPatchesFile().get(bundle);
        return patches != null ? patches : Collections.emptySet();
    }

    /**
     * The key a bundle must be signed with, or null when its source publishes
     * none. (optString turns a JSON null into the string "null".)
     */
    private static String expectedKey(JSONObject o) {
        if (!o.has("publicKey") || o.isNull("publicKey")) return null;
        String k = o.optString("publicKey", "").trim();
        return k.isEmpty() ? null : k;
    }

    private static boolean appliesTo(Patch p, String pkg) {
        List<Compatibility> compat = p.getCompatibility();
        if (compat == null) return true; // universal
        for (Compatibility c : compat) {
            if (pkg.equals(c.getPackageName())) return true;
        }
        return false;
    }

    /** Whether `p` lists `target` for `pkg` (or isn't version-specific). */
    private static boolean fits(Patch p, String pkg, String target) {
        if (target == null || p.getCompatibility() == null) return true;
        for (Compatibility c : p.getCompatibility()) {
            if (!pkg.equals(c.getPackageName())) continue;
            if (c.getTargets() == null || c.getTargets().isEmpty()) return true;
            for (AppTarget t : c.getTargets()) {
                if (t.getVersion() == null || target.equals(t.getVersion())) return true;
            }
        }
        return false;
    }

    private static String optStr(JSONObject o, String key) {
        if (!o.has(key) || o.isNull(key)) return null;
        String s = o.optString(key, "").trim();
        return s.isEmpty() ? null : s;
    }

    // ── "list": the bundle's patches in patches-list.json form ─────────────

    JSONObject list(JSONObject req) throws Exception {
        File bundle = new File(req.getString("bundle"));
        Set<Patch> patches = load(bundle, expectedKey(req));
        JSONArray arr = new JSONArray();
        for (Patch p : patches) {
            if (p.getName() == null) continue;
            JSONObject o = new JSONObject();
            o.put("name", p.getName());
            o.put("description", p.getDescription());
            o.put("default", p.getDefault());
            JSONArray compat = null;
            if (p.getCompatibility() != null) {
                compat = new JSONArray();
                for (Compatibility c : p.getCompatibility()) {
                    JSONObject co = new JSONObject();
                    co.put("packageName", c.getPackageName());
                    if (c.getName() != null) co.put("name", c.getName());
                    JSONArray targets = new JSONArray();
                    if (c.getTargets() != null) {
                        for (AppTarget t : c.getTargets()) {
                            JSONObject to = new JSONObject();
                            to.put("version", t.getVersion() == null ? JSONObject.NULL : t.getVersion());
                            JSONArray codes = new JSONArray();
                            if (t.getVersionCodes() != null) {
                                for (Integer code : t.getVersionCodes().values()) if (code != null) codes.put(code);
                            }
                            to.put("versionCodes", codes);
                            to.put("isExperimental", t.isExperimental());
                            targets.put(to);
                        }
                    }
                    co.put("targets", targets);
                    compat.put(co);
                }
            }
            o.put("compatiblePackages", compat == null ? JSONObject.NULL : compat);
            JSONArray opts = new JSONArray();
            for (Map.Entry<String, Option<?>> e : p.getOptions().entrySet()) {
                Option<?> opt = e.getValue();
                JSONObject jo = new JSONObject();
                jo.put("key", opt.getKey());
                jo.put("title", opt.getTitle());
                jo.put("description", opt.getDescription());
                jo.put("required", opt.getRequired());
                jo.put("type", String.valueOf(opt.getType()));
                jo.put("default", JSONObject.wrap(opt.getDefault()));
                jo.put("values", opt.getValues() == null ? JSONObject.NULL : JSONObject.wrap(opt.getValues()));
                opts.put(jo);
            }
            o.put("options", opts);
            arr.put(o);
        }
        JSONObject list = new JSONObject();
        list.put("version", req.optString("version", ""));
        list.put("patches", arr);
        return Events.of("patches", "source", req.optString("source"), "list", list);
    }

    // ── "run": merge → patch → write → sign ────────────────────────────────

    /** Patches of one bundle for `pkg`: the named ones, or its defaults. */
    private void select(Set<Patch> all, JSONArray names, String pkg, String target, Set<Patch> into, Set<String> seen) throws JSONException {
        Set<String> wanted = null;
        if (names != null) {
            wanted = new HashSet<>();
            for (int i = 0; i < names.length(); i++) wanted.add(names.getString(i));
        }
        // A bundle can hold same-named patches for different app versions
        // (piko: old X vs NewX). Keep the one built for `target`.
        Map<String, Patch> byName = new java.util.LinkedHashMap<>();
        for (Patch p : all) {
            if (p.getName() == null || !appliesTo(p, pkg)) continue;
            if (wanted != null ? !wanted.contains(p.getName()) : !p.getDefault()) continue;
            Patch prev = byName.get(p.getName());
            if (prev == null || (!fits(prev, pkg, target) && fits(p, pkg, target))) byName.put(p.getName(), p);
        }
        for (Patch p : byName.values()) {
            if (!seen.add(p.getName())) {
                log("warn", "Skipping duplicate patch \"" + p.getName() + "\" from another bundle");
                continue;
            }
            into.add(p);
        }
    }

    /** Attempts before giving up on patches that keep failing. */
    private static final int MAX_ATTEMPTS = 3;

    /**
     * Loads the requested patches, without the `skipped` ones. Loaded fresh
     * for every attempt: patches cache fingerprint matches of the last run.
     */
    private Set<Patch> loadSelected(JSONObject req, String pkg, Set<String> skipped) throws Exception {
        Set<Patch> selected = new LinkedHashSet<>();
        Set<String> seen = new HashSet<>();
        JSONArray bundles = req.optJSONArray("bundles");
        if (bundles != null) {
            for (int i = 0; i < bundles.length(); i++) {
                JSONObject b = bundles.getJSONObject(i);
                Set<Patch> all = load(new File(b.getString("path")), expectedKey(b));
                select(all, b.isNull("patches") ? null : b.optJSONArray("patches"), pkg,
                        optStr(b, "targetVersion"), selected, seen);
            }
        } else {
            // Single-bundle request (older format).
            Set<Patch> all = load(new File(req.getString("bundle")), expectedKey(req));
            select(all, req.isNull("patches") ? null : req.optJSONArray("patches"), pkg,
                    optStr(req, "targetVersion"), selected, seen);
        }
        selected.removeIf(p -> skipped.contains(p.getName()));
        if (req.has("options")) {
            PatchUtilsKt.setOptions(selected, toOptionsMap(req.getJSONObject("options")));
        }
        return selected;
    }

    JSONObject run(JSONObject req) throws Exception {
        String pkg = req.getString("package");
        File work = new File(req.getString("workDir"));
        File output = new File(req.getString("output"));
        deleteRecursively(work);
        //noinspection ResultOfMethodCallIgnored
        work.mkdirs();

        // Inputs: one APK, or base + splits from Play that must be merged first.
        JSONArray inputs = req.getJSONArray("inputs");
        File apk;
        Map<String, File> obb = Collections.emptyMap();
        if (inputs.length() == 1 && inputs.getString(0).endsWith(".apk")) {
            apk = new File(inputs.getString(0));
        } else {
            step("merge", "Merging split APKs");
            // A single .xapk/.apks/.apkm already is a bundle; packing it again
            // would hide its APKs (and OBBs) inside a nested zip.
            String only = inputs.length() == 1 ? inputs.getString(0) : null;
            File apks;
            if (only != null && only.toLowerCase(java.util.Locale.ROOT).matches(".*\\.(xapk|apks|apkm)$")) {
                apks = new File(only);
            } else {
                apks = new File(work, "input.apks");
                packApks(inputs, apks);
            }
            File mergeDir = new File(work, "merge");
            //noinspection ResultOfMethodCallIgnored
            mergeDir.mkdirs();
            ApkMerger.MergedBundle merged = new ApkMerger(NoOpLogger.INSTANCE)
                    .mergeBundle(apks, mergeDir, null, s -> {
                        log("info", "merge: " + s);
                        return Unit.INSTANCE;
                    });
            apk = merged.getApk();
            obb = merged.getObbFiles();
        }

        // Patches that fail are skipped and the APK is patched again from
        // scratch without them (never written half-patched). Patches that
        // depend on a failed one fail too, so they go in the same round.
        Set<String> skipped = new LinkedHashSet<>();
        // Failed dependency -> its error, and how many patches it took down.
        Map<String, String> culpritError = new java.util.LinkedHashMap<>();
        Map<String, Integer> culpritCount = new java.util.LinkedHashMap<>();
        File unsigned = new File(work, "patched-unsigned.apk");
        int applied = 0;
        int requested = -1;
        for (int attempt = 1; ; attempt++) {
            step("load", "Loading patches");
            Set<Patch> selected = loadSelected(req, pkg, skipped);
            if (selected.isEmpty()) {
                throw new IllegalStateException(skipped.isEmpty()
                        ? "No patches selected for " + pkg
                        : "None of the selected patches work on this version");
            }
            if (requested < 0) requested = selected.size();
            log("info", "Applying " + selected.size() + " patches");

            step("patch", "Patching");
            // Fresh folders per attempt: reusing the last attempt's ones broke
            // writing resources (public.xml.tmp vanished under the patcher).
            deleteRecursively(new File(work, "patcher-tmp-" + (attempt - 1)));
            deleteRecursively(new File(work, "workspace-" + (attempt - 1)));
            File tmp = new File(work, "patcher-tmp-" + attempt);
            File workspace = new File(work, "workspace-" + attempt);
            PatcherConfig config = new PatcherConfig(
                    apk, tmp, Collections.emptySet(), NoOpDexVerifier.INSTANCE, workspace,
                    null, false,
                    (task, done, total) -> out.emit(Events.of("progress", "task", task.name(), "done", done, "total", total)),
                    obb);

            try (Patcher patcher = new Patcher(config)) {
                patcher.plusAssign(selected);
                Flow<PatchResult> flow = patcher.invoke(p -> {
                    out.emit(Events.of("patch", "name", String.valueOf(p.getName()), "state", "running"));
                    return Unit.INSTANCE;
                });
                List<String> failures = new ArrayList<>();
                Set<String> failedNames = new LinkedHashSet<>();
                for (PatchResult r : collect(flow)) {
                    String name = r.getPatch().getName();
                    if (r.getException() != null) {
                        android.util.Log.e("YamakoPatch", "Patch failed: " + name, r.getException());
                        // An unnamed patch is an internal dependency (it may
                        // even fail in its finalize step, after its users
                        // succeeded): blame the selected patches using it.
                        Set<String> blamed = new LinkedHashSet<>();
                        if (name != null) blamed.add(name);
                        else blamed.addAll(usersOf(r.getPatch(), selected));
                        failedNames.addAll(blamed);
                        String culprit = culprit(r.getException(), name);
                        if (culprit != null) {
                            culpritError.putIfAbsent(culprit, innermost(r.getException()));
                            culpritCount.merge(culprit, Math.max(1, blamed.size()), Integer::sum);
                        }
                        String label = name != null ? name
                                : blamed.isEmpty() ? "Internal patch" : "Needed by " + String.join(", ", blamed);
                        failures.add(label + ": " + rootCause(r.getException()));
                        if (name != null || !blamed.isEmpty()) {
                            for (String b : blamed) {
                                out.emit(Events.of("patch", "name", b, "state", "failed",
                                        "error", Events.stackTrace(r.getException())));
                            }
                        } else {
                            log("error", label + ": " + rootCause(r.getException()));
                        }
                    } else {
                        out.emit(Events.of("patch", "name", String.valueOf(name), "state", "done"));
                    }
                }
                if (failures.isEmpty()) {
                    step("write", "Writing APK");
                    patcher.writeApk(unsigned);
                    applied = selected.size();
                    break;
                }
                // "stop": the user doesn't want a build without some patches.
                boolean stop = "stop".equals(req.optString("onFailure", "skip"));
                if (stop || failedNames.isEmpty() || attempt >= MAX_ATTEMPTS) {
                    throw new IllegalStateException("Patches failed:\n" + String.join("\n", failures));
                }
                // A build without most of the patches isn't worth installing:
                // usually one core patch broke and everything needs it.
                Set<String> wouldSkip = new LinkedHashSet<>(skipped);
                wouldSkip.addAll(failedNames);
                if (wouldSkip.size() * 2 > requested) {
                    throw new IllegalStateException(wouldSkip.size() + " of " + requested
                            + " patches don't work on this version, so nothing was installed.\n"
                            + describeCulprits(culpritError, culpritCount)
                            + "\nThe patches probably need an update for this app version.");
                }
                skipped.addAll(failedNames);
                log("warn", "Skipping " + failedNames.size() + " patch(es) that don't work on this version, patching again");
                out.emit(Events.of("retry", "skipped", new JSONArray(failedNames)));
            }
        }

        step("sign", "Signing");
        File keystore = new File(req.getString("keystore"));
        String alias = req.optString("keyAlias", "Yamako");
        String password = req.optString("keyPassword", "Yamako");
        //noinspection ResultOfMethodCallIgnored
        output.getParentFile().mkdirs();
        ApkUtils.INSTANCE.signApk(unsigned, output, "Yamako",
                new ApkUtils.KeyStoreDetails(keystore, null, alias, password), Build.VERSION.SDK_INT);

        deleteRecursively(work);
        return Events.of("finished", "output", output.getAbsolutePath(), "patches", applied,
                "skipped", new JSONArray(skipped),
                "causes", describeCulprits(culpritError, culpritCount));
    }

    private static final java.util.regex.Pattern DEPENDS =
            java.util.regex.Pattern.compile("depends on [\"']([^\"']+)[\"']");

    /**
     * The patch that really failed: the deepest "depends on X" in the cause
     * chain (one broken core patch takes all its users down), else `name`.
     */
    static String culprit(Throwable t, String name) {
        String found = null;
        for (Throwable c = t; c != null; c = c.getCause() == c ? null : c.getCause()) {
            String m = c.getMessage();
            if (m == null) continue;
            java.util.regex.Matcher mt = DEPENDS.matcher(m);
            while (mt.find()) found = mt.group(1);
        }
        return found != null ? found : name;
    }

    /** Message of the innermost cause, with fingerprint class names shortened. */
    static String innermost(Throwable t) {
        Throwable root = t;
        while (root.getCause() != null && root.getCause() != root) root = root.getCause();
        String msg = root.getMessage() != null ? root.getMessage() : root.getClass().getSimpleName();
        // "a.b.c.FooFingerprint@1a2b" -> "FooFingerprint"
        return msg.replaceAll("[\\w.$]*\\.(\\w+Fingerprint)@[0-9a-f]+", "$1");
    }

    /** One line per patch that broke, with how many patches needed it. */
    static String describeCulprits(Map<String, String> errors, Map<String, Integer> counts) {
        StringBuilder sb = new StringBuilder();
        for (Map.Entry<String, String> e : errors.entrySet()) {
            int n = counts.getOrDefault(e.getKey(), 1);
            // "ChatActionBarButtonPatch.chatActionBarButtonPatch" -> "ChatActionBarButtonPatch"
            String who = e.getKey().replaceAll("^(\\w+Patch)\\..*$", "$1");
            if (sb.length() > 0) sb.append('\n');
            sb.append(n > 1 ? who + " failed and " + n + " patches need it: " : who + ": ").append(e.getValue());
        }
        return sb.toString();
    }

    /** Names of the patches in `selected` that depend on `dep`, directly or not. */
    private static Set<String> usersOf(Patch dep, Set<Patch> selected) {
        Set<String> users = new LinkedHashSet<>();
        for (Patch p : selected) {
            if (p.getName() != null && dependsOn(p, dep, new HashSet<>())) users.add(p.getName());
        }
        return users;
    }

    private static boolean dependsOn(Patch p, Patch dep, Set<Patch> visited) {
        if (!visited.add(p)) return false;
        for (Patch d : p.getDependencies()) {
            if (d == dep || dependsOn(d, dep, visited)) return true;
        }
        return false;
    }

    /**
     * The innermost cause of a patch failure. "X depends on Y, which raised an
     * exception" hides the real error (e.g. a fingerprint that didn't match).
     */
    static String rootCause(Throwable t) {
        Throwable root = t;
        while (root.getCause() != null && root.getCause() != root) root = root.getCause();
        String msg = root.getMessage();
        String type = root.getClass().getSimpleName();
        if (root == t) return msg != null ? msg : type;
        return t.getMessage() + " → " + type + (msg != null ? ": " + msg : "");
    }

    @SuppressWarnings({"unchecked", "rawtypes"})
    private static List<PatchResult> collect(Flow<PatchResult> flow) throws InterruptedException {
        // suspend fun Flow<T>.toList(): call it with runBlocking's continuation.
        Function2 block = (scope, cont) -> FlowKt.toList((Flow) flow, new ArrayList<>(), (Continuation) cont);
        return (List<PatchResult>) BuildersKt.runBlocking(EmptyCoroutineContext.INSTANCE, block);
    }

    /** JSON {patch: {key: value}} → Map with lists instead of JSONArrays. */
    private static Map<String, Map<String, Object>> toOptionsMap(JSONObject json) throws JSONException {
        Map<String, Map<String, Object>> map = new HashMap<>();
        for (Iterator<String> it = json.keys(); it.hasNext(); ) {
            String patch = it.next();
            JSONObject values = json.getJSONObject(patch);
            Map<String, Object> m = new HashMap<>();
            for (Iterator<String> k = values.keys(); k.hasNext(); ) {
                String key = k.next();
                m.put(key, unwrap(values.get(key)));
            }
            map.put(patch, m);
        }
        return map;
    }

    private static Object unwrap(Object v) throws JSONException {
        if (v == JSONObject.NULL) return null;
        if (v instanceof JSONArray) {
            JSONArray a = (JSONArray) v;
            List<Object> list = new ArrayList<>();
            for (int i = 0; i < a.length(); i++) list.add(unwrap(a.get(i)));
            return list;
        }
        return v;
    }

    /** base.apk + splits → a STORED .apks archive ApkMerger understands. */
    private static void packApks(JSONArray inputs, File dest) throws IOException, JSONException {
        byte[] buf = new byte[1 << 16];
        try (ZipOutputStream zip = new ZipOutputStream(new FileOutputStream(dest))) {
            for (int i = 0; i < inputs.length(); i++) {
                File f = new File(inputs.getString(i));
                ZipEntry e = new ZipEntry(f.getName());
                e.setMethod(ZipEntry.STORED);
                e.setSize(f.length());
                e.setCompressedSize(f.length());
                e.setCrc(crc(f));
                zip.putNextEntry(e);
                try (InputStream in = new FileInputStream(f)) {
                    int n;
                    while ((n = in.read(buf)) > 0) zip.write(buf, 0, n);
                }
                zip.closeEntry();
            }
        }
    }

    private static long crc(File f) throws IOException {
        CRC32 crc = new CRC32();
        byte[] buf = new byte[1 << 16];
        try (InputStream in = new FileInputStream(f)) {
            int n;
            while ((n = in.read(buf)) > 0) crc.update(buf, 0, n);
        }
        return crc.getValue();
    }

    static void deleteRecursively(File f) {
        if (!f.exists()) return;
        // Patches may leave read-only dirs behind (W^X on Android 15).
        //noinspection ResultOfMethodCallIgnored
        f.setWritable(true);
        File[] children = f.listFiles();
        if (children != null) for (File c : children) deleteRecursively(c);
        //noinspection ResultOfMethodCallIgnored
        f.delete();
    }
}
