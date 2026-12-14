const thumbEl = document.getElementById("thumb");
const titleEl = document.getElementById("nowTitle");
const statusEl = document.getElementById("nowStatus");
const pauseBtn = document.getElementById("pauseBtn");
const tokenEl = document.getElementById("token");

let enabled = true;

function render(v) {
  enabled = v.bridgeEnabled !== false;
  pauseBtn.textContent = enabled ? "Pause broadcast" : "Resume broadcast";
  const p = v.lastPresence || {};
  titleEl.textContent = p.title || "Nothing broadcasting yet";
  statusEl.textContent = enabled
    ? p.status || "Open a gallery or reader page on nhentai.net"
    : "Paused — resume to broadcast again";
  if (p.image) {
    thumbEl.src = p.image;
    thumbEl.style.display = "block";
  } else {
    thumbEl.style.display = "none";
  }
  tokenEl.value = v.bridgeToken || "";
}

function refresh() {
  chrome.storage.local.get(["bridgeToken", "bridgeEnabled", "lastPresence"], render);
}

chrome.storage.local.get(["bridgeToken", "bridgeEnabled", "lastPresence"], render);
chrome.storage.onChanged.addListener((changes, area) => {
  if (area === "local") refresh();
});

pauseBtn.addEventListener("click", () => {
  chrome.storage.local.set({ bridgeEnabled: !enabled });
});

tokenEl.addEventListener("change", () => {
  chrome.storage.local.set({ bridgeToken: tokenEl.value.trim() });
});
