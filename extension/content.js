// Extracts the current NHentai gallery/reader title + reading progress
// and forwards changes to GameRPC via the background worker.
(function () {
  if (window.__gamerpcNhentaiBridge) return; // double-injection guard
  window.__gamerpcNhentaiBridge = true;
  let lastSent = "";
  let cachedToken = "";
  let enabled = true;

  chrome.storage.local.get(["bridgeToken", "bridgeEnabled"], (v) => {
    cachedToken = v.bridgeToken || "";
    enabled = v.bridgeEnabled !== false;
  });
  chrome.storage.onChanged.addListener((changes) => {
    if (changes.bridgeToken) cachedToken = changes.bridgeToken.newValue || "";
    if (changes.bridgeEnabled) {
      enabled = changes.bridgeEnabled.newValue !== false;
      if (enabled) {
        // Resumed from the popup: re-send the current page immediately
        // instead of waiting for a status change.
        lastSent = "";
        tick();
      } else {
        try { chrome.runtime.sendMessage({ type: "bridge:clear" }); } catch (e) {}
      }
    }
  });

  function galleryId() {
    const m = location.pathname.match(/^\/g\/(\d+)/);
    return m ? m[1] : null;
  }
  function pageNum() {
    const m = location.pathname.match(/^\/g\/\d+\/(\d+)/);
    return m ? parseInt(m[1], 10) : 0;
  }
  // NHentai's grey prefix "(FF46) [Circle (Artist)]" and grey suffix
  // "| subtitle (Series) [tags]" wrap the bold main title. When the
  // bold span isn't found (markup varies by page), strip them textually.
  function stripNhentaiTitle(t) {
    let s = t.split(" | ")[0].trim();
    let prev;
    do {
      prev = s;
      s = s.replace(/^\[[^\]]*\]\s*/, "").replace(/^\([^)]*\)\s*/, "");
    } while (s !== prev);
    return s.trim() || t;
  }
  function domTitle() {
    const h =
      document.querySelector("h1.title") ||
      document.querySelector(".gallery-title h1") ||
      document.querySelector("#gallery-container h1") ||
      document.querySelector("h1");
    if (h) {
      // NHentai renders only the main title bold/white (span.english /
      // span.japanese) between grey prefix/suffix spans — use just that.
      const bold = h.querySelector("span.english, span.japanese");
      if (bold && bold.innerText && bold.innerText.trim()) {
        return bold.innerText.trim().split("\n")[0].trim();
      }
      if (h.innerText && h.innerText.trim()) {
        return stripNhentaiTitle(h.innerText.trim().split("\n")[0].trim());
      }
    }
    const t = document.title
      .replace(/\s*»\s*NHentai.*$/i, "")
      .replace(/\s*-\s*NHentai$/i, "")
      .trim();
    return t && t.toLowerCase() !== "nhentai" ? t : "";
  }
  function pageImage() {
    const og = document.querySelector('meta[property="og:image"]');
    if (og && og.content) return og.content;
    const img =
      document.querySelector("#cover img") || document.querySelector("img.cover");
    return img && img.src ? img.src : "";
  }
  function domTotalPages() {
    const txt = document.body ? document.body.innerText : "";
    const m = txt.match(/(\d+)\s*pages/i);
    return m ? parseInt(m[1], 10) : 0;
  }

  const apiCache = {};
  async function apiInfo(id) {
    if (id in apiCache) return apiCache[id];
    try {
      const ctrl = new AbortController();
      const timer = setTimeout(() => ctrl.abort(), 5000);
      let r;
      try {
        r = await fetch("https://nhentai.net/api/gallery/" + id, {
          headers: { Accept: "application/json" },
          signal: ctrl.signal,
        });
      } finally {
        clearTimeout(timer);
      }
      if (!r.ok) throw new Error("http " + r.status);
      const j = await r.json();
      const info = {
        title:
          (j.title && (j.title.english || j.title.japanese || j.title.pretty)) || "",
        total: j.num_pages || 0,
      };
      apiCache[id] = info;
      return info;
    } catch (e) {
      apiCache[id] = { title: "", total: 0 };
      return apiCache[id];
    }
  }

  async function collect() {
    const id = galleryId();
    if (!id) return null;
    let title = domTitle();
    let total = domTotalPages();
    if (!title || !total) {
      const info = await apiInfo(id);
      if (!title) title = info.title;
      if (!total) total = info.total;
    }
    if (!title) return null;
    const page = pageNum();
    const status = page > 0
      ? "Page " + page + (total ? " of " + total : "")
      : total
        ? total + " pages"
        : "Reading";
    return { title, status, url: location.href, image: pageImage() };
  }

  async function tick() {
    if (!enabled) return;
    const p = await collect();
    if (!p) return;
    const key = p.title + "|" + p.status + "|" + (p.image || "");
    if (key === lastSent) return;
    lastSent = key;
    try {
      chrome.runtime.sendMessage({ type: "bridge:presence", payload: p });
    } catch (e) { /* background asleep: next tick retries via changed key guard reset below */ lastSent = ""; }
  }

  tick();
  setInterval(tick, 3000);
  window.addEventListener("popstate", () => { lastSent = ""; tick(); });
  window.addEventListener("pagehide", () => {
    try {
      const payload = JSON.stringify({ clear: true, token: cachedToken });
      navigator.sendBeacon(
        "http://127.0.0.1:47822/presence",
        new Blob([payload], { type: "text/plain" })
      );
    } catch (e) {}
    try { chrome.runtime.sendMessage({ type: "bridge:clear" }); } catch (e) {}
  }, { capture: true });
})();
