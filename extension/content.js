// Extracts the current NHentai gallery/reader title + reading progress
// and forwards changes to GameRPC via the background worker.
(function () {
  if (window.__gamerpcNhentaiBridge) return; // double-injection guard
  window.__gamerpcNhentaiBridge = true;
  let lastSent = "";
  let lastSentAt = 0;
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
    const cleaned = s.trim().replace(/\s*-\s*Page\s*\d+\s*$/i, "").trim();
    return cleaned || t;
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
    return t && t.toLowerCase() !== "nhentai" ? stripNhentaiTitle(t) : "";
  }
  function pageImage(id) {
    const key = "gamerpc-cover-" + id;
    let saved = "";
    try { saved = localStorage.getItem(key) || ""; } catch (e) {}
    let found = "";
    const metas = [
      document.querySelector('meta[property="og:image"]'),
      document.querySelector('meta[name="twitter:image"]'),
      document.querySelector('link[rel="image_src"]'),
    ];
    for (const m of metas) {
      const v = m && (m.content || m.href);
      if (v && v.indexOf("/galleries/") >= 0) { found = v; break; }
    }
    if (!found) {
      const img =
        document.querySelector("#cover img") ||
        document.querySelector("img.cover") ||
        document.querySelector(".gallery-info img");
      found = img && img.src ? img.src : "";
    }
    const apiCover = (apiCache[id] && apiCache[id].cover) || "";
    let chosen = "";
    if (found && found.indexOf("cover") >= 0) chosen = found;
    else if (apiCover) chosen = apiCover;
    else if (saved) chosen = saved;
    else chosen = found;
    if (chosen && chosen.indexOf("cover") >= 0) {
      try { localStorage.setItem(key, chosen); } catch (e) {}
    }
    return chosen;
  }
  function domTotalPages() {
    const txt = document.body ? document.body.innerText : "";
    const m =
      txt.match(/(\d+)\s*pages/i) ||
      txt.match(/pages\s*[:#-]?\s*(\d+)/i) ||
      txt.match(/(\d+)\s*\/\s*(\d+)/); // reader counter "1 / 24"
    return m ? parseInt(m[m.length - 1], 10) : 0;
  }

  const apiCache = {};
  async function apiInfo(id) {
    if (id in apiCache) return apiCache[id];
    try {
      const ctrl = new AbortController();
      const timer = setTimeout(() => ctrl.abort(), 3000);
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
      let cover = "";
      const cov = j.images && j.images.cover;
      if (cov) {
        if (cov.url) cover = cov.url;
        else if (j.media_id && cov.t) {
          const ext = { j: "jpg", p: "png", g: "gif" }[cov.t] || "jpg";
          cover = "https://i.nhentai.net/galleries/" + j.media_id + "/cover." + ext;
        }
      }
      const info = {
        title:
          (j.title && (j.title.english || j.title.japanese || j.title.pretty)) || "",
        total: j.num_pages || 0,
        cover,
      };
      apiCache[id] = info;
      return info;
    } catch (e) {
      // Don't cache failures: the next tick retries (APIs hiccup).
      return { title: "", total: 0 };
    }
  }

  // Reliable page total: fetch the gallery page (same-origin) and read
  // its info box. Runs in the background; result is cached in memory
  // and localStorage so reader pages show "1/200" from the first tick.
  const totalPending = {};
  function fetchGalleryTotal(id) {
    if ((apiCache[id] && apiCache[id].total) || totalPending[id]) return;
    totalPending[id] = true;
    fetch("https://nhentai.net/g/" + id + "/")
      .then((r) => (r.ok ? r.text() : ""))
      .then((html) => {
        if (!html) return;
        const m =
          html.match(/(\d+)\s*pages/i) || html.match(/pages\s*[:#-]?\s*(\d+)/i);
        if (m) {
          const total = parseInt(m[m.length - 1], 10);
          if (total > 0) {
            apiCache[id] = { ...(apiCache[id] || { title: "", cover: "" }), total };
            try { localStorage.setItem("gamerpc-total-" + id, String(total)); } catch (e) {}
          }
        }
      })
      .catch(() => {})
      .finally(() => { delete totalPending[id]; });
  }

  async function collect() {
    const id = galleryId();
    if (!id) return null;
    let title = domTitle();
    let total = domTotalPages();
    if (!total) {
      try { total = parseInt(localStorage.getItem("gamerpc-total-" + id) || "0", 10) || 0; } catch (e) {}
    }
    if (!total && apiCache[id] && apiCache[id].total) total = apiCache[id].total;
    if (total) {
      try { localStorage.setItem("gamerpc-total-" + id, String(total)); } catch (e) {}
    } else {
      fetchGalleryTotal(id);
    }
    if (!title || !total) {
      const pr = apiInfo(id);
      if (!title) {
        // Title unknown: wait for the API (bounded by its 3s timeout).
        const info = await pr;
        title = info.title;
        if (!total) total = info.total;
      } else {
        // Title known: don't block sending on the page total. The API
        // result lands in apiCache and the next tick picks it up.
        pr.then((info) => {
          if (info && info.total) apiCache[id] = info;
        });
        if (!total && apiCache[id] && apiCache[id].total) total = apiCache[id].total;
      }
    }
    if (!title) return null;
    const page = pageNum();
    const status = page > 0
      ? page + (total ? "/" + total : "")
      : total
        ? total + " pages"
        : "Reading";
    return {
      title,
      status,
      url: "https://nhentai.net/g/" + id + "/" + (page > 0 ? page + "/" : ""),
      image: pageImage(id),
    };
  }

  async function tick() {
    if (!enabled) return;
    const p = await collect();
    if (!p) {
      // Left the gallery (SPA back/home navigation): clear once.
      if (lastSent) {
        lastSent = "";
        lastSentAt = 0;
        try { chrome.runtime.sendMessage({ type: "bridge:clear" }); } catch (e) {}
      }
      return;
    }
    const key = p.title + "|" + p.status + "|" + (p.image || "");
    // Heartbeat: re-send the unchanged presence every 15s so the app
    // never times it out while this tab stays open. Changed title/
    // status/image still sends immediately.
    const now = Date.now();
    if (key === lastSent && now - lastSentAt < 15000) return;
    lastSent = key;
    lastSentAt = now;
    try {
      chrome.runtime.sendMessage({ type: "bridge:presence", payload: p });
    } catch (e) { /* background asleep: next tick retries via changed key guard reset below */ lastSent = ""; lastSentAt = 0; }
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
      // Belt-and-suspenders: keepalive fetch straight to the bridge
      // (the runtime message below is the primary path).
      fetch("http://127.0.0.1:47822/presence", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: payload,
        keepalive: true,
      }).catch(() => {});
    } catch (e) {}
    try { chrome.runtime.sendMessage({ type: "bridge:clear" }); } catch (e) {}
  }, { capture: true });
})();
