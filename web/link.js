// Builds and opens yamako:// links. Used by the home page and the redirect pages.
const Yamako = (() => {
  const PACKAGE = "dev.xacnio.yamako";
  const SITE = "https://xacnio.github.io/yamako";
  const DOWNLOAD = "https://github.com/xacnio/yamako/releases/latest";
  const REPO = /^[\w.-]+\/[\w.-]+$/;
  const APP_ID = /^[A-Za-z][\w]*(\.[A-Za-z][\w]*)+$/;

  // "owner/repo" or a github.com link -> https://github.com/owner/repo
  function githubRepo(input) {
    const text = (input || "").trim().replace(/\.git$/, "").replace(/\/+$/, "");
    if (REPO.test(text)) return `https://github.com/${text}`;
    let url;
    try {
      url = new URL(/^https?:\/\//i.test(text) ? text : `https://${text}`);
    } catch {
      return null;
    }
    if (url.hostname !== "github.com" && url.hostname !== "www.github.com") return null;
    const parts = url.pathname.split("/").filter(Boolean);
    if (parts.length < 2) return null;
    const repo = `${parts[0]}/${parts[1]}`;
    return REPO.test(repo) ? `https://github.com/${repo}` : null;
  }

  // A bundle: "owner/repo", a github.com link or any https:// URL.
  function bundleSource(input) {
    const text = (input || "").trim();
    if (REPO.test(text)) return text;
    const repo = githubRepo(text);
    if (repo) return repo;
    try {
      const url = new URL(text);
      return url.protocol === "https:" ? url.href : null;
    } catch {
      return null;
    }
  }

  // An app to patch, optionally with the bundle it needs: { app, bundle }.
  function patchTarget(app, bundle) {
    const id = (app || "").trim();
    if (!APP_ID.test(id)) return null;
    if (!(bundle || "").trim()) return { app: id, bundle: null };
    const source = bundleSource(bundle);
    return source ? { app: id, bundle: source } : null;
  }

  // action: "add" (GitHub app), "bundle" (patch bundle) or "patch" (app + bundle).
  function target(action, input, bundle) {
    if (action === "patch") return patchTarget(input, bundle);
    return action === "bundle" ? bundleSource(input) : githubRepo(input);
  }

  // The part after yamako://
  function path(action, value) {
    if (action === "patch") {
      return `patch/${value.app}` + (value.bundle ? `?bundle=${encodeURIComponent(value.bundle)}` : "");
    }
    return `${action}/${encodeURIComponent(value)}`;
  }

  function appLink(action, value) {
    return `yamako://${path(action, value)}`;
  }

  // Chrome on Android opens the app, or the download page when it isn't installed.
  function intentLink(action, value) {
    return (
      `intent://${path(action, value)}#Intent;scheme=yamako;package=${PACKAGE};` +
      `S.browser_fallback_url=${encodeURIComponent(DOWNLOAD)};end`
    );
  }

  const short = (value) => encodeURIComponent(value.replace(/^https:\/\/github\.com\//, "")).replace(/%2F/g, "/");

  function webLink(action, value) {
    if (action === "patch") {
      return `${SITE}/patch/?app=${value.app}` + (value.bundle ? `&bundle=${short(value.bundle)}` : "");
    }
    return `${SITE}/${action}/?${action === "bundle" ? "url" : "repo"}=${short(value)}`;
  }

  function openLink(action, value) {
    return /Android/i.test(navigator.userAgent) ? intentLink(action, value) : appLink(action, value);
  }

  return { SITE, DOWNLOAD, target, appLink, webLink, openLink };
})();

// Link pages: <body data-action="add|bundle|patch">.
document.addEventListener("DOMContentLoaded", () => {
  const action = document.body.dataset.action;
  if (!action) return;
  const params = new URLSearchParams(location.search);
  const raw = action === "patch" ? params.get("app") : params.get("repo") || params.get("url") || location.hash.slice(1);
  const value = Yamako.target(action, raw, params.get("bundle"));
  const $ = (id) => document.getElementById(id);
  if (!value) {
    $("title").textContent = raw ? "This link isn't valid" : "Nothing to open";
    $("title").classList.add("error");
    $("target").textContent = raw || "The link has no app, repository or bundle in it.";
    $("open").hidden = true;
    return;
  }
  $("target").textContent =
    action === "patch"
      ? value.app + (value.bundle ? ` · ${value.bundle.replace(/^https:\/\/(github\.com\/)?/, "")}` : "")
      : value.replace(/^https:\/\//, "");
  const link = Yamako.openLink(action, value);
  $("open").href = link;
});
