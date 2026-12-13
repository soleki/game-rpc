# GameRPC NHentai Bridge (Chrome extension)

Sends the NHentai gallery/reader you're viewing (title + page progress) to
the GameRPC desktop app on this PC, which broadcasts it as your Discord
Rich Presence: **title** as the big line, your configured Details/State
lines (Settings → Browser Bridge, `{status}` placeholder supported), and
an elapsed reading timer.

Communication is localhost-only: extension → `http://127.0.0.1:47822/presence`
→ GameRPC. Nothing leaves your PC.

## Install

1. Open your Chromium browser's extensions page:
   - Chrome: `chrome://extensions`
   - Brave: `brave://extensions`
   - Edge: `edge://extensions`
2. Turn on **Developer mode** (top right).
3. Click **Load unpacked** and select this `extension/` folder.
4. (Optional) In GameRPC **Settings → Browser Bridge**, set a token and
   enter the same token in the extension popup (toolbar icon) — this stops
   other local pages/apps from posting fake bridge events.
5. Open any gallery or reader page on <https://nhentai.net> — its title
   appears on your Discord status within a few seconds. Page changes
   update the status line; closing/leaving the tab clears it (or it times
   out after ~30s without events).

## Customize

In GameRPC → **Settings (⚙) → Browser Bridge**:

- **Enable browser bridge** — master switch for accepting events
- **Token** — optional shared secret (must match the extension popup)
- **Details line / State line** — text templates; `{status}` is replaced
  with e.g. `Page 12 of 24`. Defaults: Details = `Reading on NHentai`,
  State = `{status}`
- **Show elapsed time** — Discord's elapsed counter for the reading session
  (resets when the title changes)

While a bridge presence is live it takes precedence over game detection;
stopping it (close the tab, or just wait for the timeout) resumes games.
