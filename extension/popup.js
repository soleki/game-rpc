const enabledEl = document.getElementById("enabled");
const tokenEl = document.getElementById("token");

chrome.storage.local.get(["bridgeToken", "bridgeEnabled"], (v) => {
  tokenEl.value = v.bridgeToken || "";
  enabledEl.checked = v.bridgeEnabled !== false;
});

enabledEl.addEventListener("change", () => {
  chrome.storage.local.set({ bridgeEnabled: enabledEl.checked });
});

tokenEl.addEventListener("change", () => {
  chrome.storage.local.set({ bridgeToken: tokenEl.value.trim() });
});
