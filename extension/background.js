// Forwards NHentai reading events from the content script to the
// GameRPC desktop app's localhost bridge (127.0.0.1:47822).
const BRIDGE_URL = "http://127.0.0.1:47822/presence";

async function postToBridge(payload) {
  const settings = await chrome.storage.local.get(["bridgeToken", "bridgeEnabled"]);
  if (settings.bridgeEnabled === false) return;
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

chrome.runtime.onMessage.addListener((msg) => {
  if (!msg || typeof msg !== "object") return;
  if (msg.type === "bridge:presence" && msg.payload) {
    postToBridge(msg.payload);
  } else if (msg.type === "bridge:clear") {
    postToBridge({ clear: true });
  }
});
