// Forwards NHentai reading events from the content script to the
// GameRPC desktop app's localhost bridge (127.0.0.1:47822).
const BRIDGE_URL = "http://127.0.0.1:47822/presence";

async function postToBridge(payload, force = false) {
  const settings = await chrome.storage.local.get(["bridgeToken", "bridgeEnabled"]);
  if (!force && settings.bridgeEnabled === false) return;
  try {
    await fetch(BRIDGE_URL, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ ...payload, token: settings.bridgeToken || "" }),
    });
  } catch (e) {
    // GameRPC not running (or bridge disabled) — fail silently.
  }
}

// Pausing from the popup clears the live presence right away.
chrome.storage.onChanged.addListener((changes) => {
  if (changes.bridgeEnabled && changes.bridgeEnabled.newValue === false) {
    postToBridge({ clear: true }, true);
  }
});

// Inject into tabs that were already open before the extension was
// installed/reloaded (content scripts only run on fresh page loads).
chrome.tabs.onUpdated.addListener((tabId, info, tab) => {
  if (info.status !== "complete" || !tab.url) return;
  if (!/^https:\/\/nhentai\.net\/g\/\d+/.test(tab.url)) return;
  chrome.scripting
    .executeScript({ target: { tabId }, files: ["content.js"] })
    .catch(() => {});
});

chrome.runtime.onMessage.addListener((msg) => {
  if (!msg || typeof msg !== "object") return;
  if (msg.type === "bridge:presence" && msg.payload) {
    // Remember the latest title/status/cover for the popup preview.
    chrome.storage.local.set({
      lastPresence: {
        title: msg.payload.title || "",
        status: msg.payload.status || "",
        image: msg.payload.image || "",
        at: Date.now(),
      },
    });
    postToBridge(msg.payload);
  } else if (msg.type === "bridge:clear") {
    postToBridge({ clear: true }, true);
  }
});
