<p align="center">
  <img src="assets/game-rpc.png" width="128" alt="Game RPC icon">
</p>

# Game RPC

A tiny Rust tray app that shows **any game/app you focus** on your Discord
profile as Rich Presence — including games Discord's built-in detection
misses. No Discord login, no bot, no token: it talks to your already-open
Discord desktop app over its local IPC pipe.

- Single exe, ~6.5 MB (`GameRPC.exe`)
- Lives in the system tray; closing the window hides it to the tray
  (right-click tray icon → Pause / Show-Hide / Quit)
- Asks before showing anything new: **Show once / Always allow / Block /
  Ignore this time**

## One-time setup (2 minutes, in your browser)

The app needs a free Discord **Application ID** so Discord knows which
app name/art to display:

1. Double-click `GameRPC.exe`. In **Settings**, click
   **Open Developer Portal** → sign in (browser, once).
2. **New Application** → name it whatever you want shown on Discord
   (e.g. `My Games`). No bot needed.
3. Copy the **Application ID** from the General Information page and
   paste it into Settings → **Save & Connect**.
4. Keep the Discord **desktop** app open, with
   User Settings → Activity Privacy → *Share your activity status* ON.

That's it — the app never sees your password or token.

## How it works

- Every ~1.2 s it checks the foreground window (exe + title). After
  ~2 s in front, an unknown app pops the app window to the front with
  the *“show on Discord?”* prompt. Nothing is published before you
  answer, unless you turned off *Ask* in Settings.
- **Always allow** → shown automatically next time you focus it.
  **Block** → never asked again. **Show once** → only this session.
- The Managed Apps & Games list is the main screen (searchable):
  flip the emerald toggle per app to publish/hide it (live, even
  while it's showing; *Broadcasting* badge while live). Image URL,
  asset key and icon export/upload live under *Status details*
  (including *Upload image file…* for your own high-res artwork).
  Ask-first prompting is a global Settings toggle; Pause is in
  Settings, the tray menu, and the footer gear opens Settings.
- **Smart auto-ignore:** browsers, terminals and system utilities
  (`chrome/msedge/firefox/brave/opera`, `WindowsTerminal/cmd/
  powershell`, `explorer/Taskmgr/SearchHost`) never trigger the
  prompt unless you add them manually (+ Add .exe / toggle them on)
  or enable *Detect browsers & utilities* in Settings.
- **Custom lines:** per app under *Status details* — custom
  Details/State text (blank = default) and a Show elapsed time
  toggle (default: inherit the global setting).
- Optional *Auto-clear on focus loss*: clears the status ~2s after
  the shown app stops being the focused window (off by default;
  presence normally persists while the game runs in the background).
- **Custom Status** button (status row): opens a composer like the
  detection card — title, activity type (Playing/Listening/
  Watching/Competing), custom Line 2/Line 3, picture via image URL
  or uploaded image file, and a Show elapsed time toggle. While
  live it takes precedence over game detection; the preset saves.
- **Thumbnails (per game, in priority order):** your manual Image URL
  or portal Asset key → square exe icon uploaded automatically
  (Discord's slot is square; landscape capsules get centre-cropped)
  → Steam portrait capsule resolved by *appid* from the game's
  `appmanifest_*.acf` → Steam store search by name (no API key) →
  your Discord app's default icon. The manual Steam ↻ button fetches
  Steam art on demand and replaces the current thumbnail.
  Discord only accepts a public image URL or a portal-uploaded asset
  key, never a local file. The exe's own icon is shown in the app's
  prompt/list for identification, and **Export icon PNG** (largest
  embedded size, up to 256×256) saves it for uploading to the portal
  as an asset key for non-Steam games. Optionally paste your own
  portal app's **Bot Token** in Settings: icons then auto-upload to
  your app as portal assets (rendered in voice tiles too) instead of
  Catbox. The token stays in your local config only — never share it.
  **Upload icon online** (opt-in,
  per app) instead uploads that PNG anonymously to catbox.moe and
  fills the app's Image URL with the returned public link — convenient,
  but that third-party host's links aren't guaranteed permanent. The
  *Auto-upload exe icon* setting (default on) does that upload
  automatically when a game has no thumbnail from any other source,
  and one-time repairs older auto-fetched landscape Steam capsules
  to the square icon at startup.
  The game name is sent as the activity title (Settings toggle), so
  the card reads "Playing \<game\>" instead of your app's name.
  Rename any game in the detection prompt or the *Title:* field in
  *My Apps* — the change is saved and pushed to Discord live.
- Presence clears when the shown game exits. Alt-Tabbing away does
  **not** clear it (same as native Discord game detection).
- Settings, allow/block list and image URLs persist in
  `%APPDATA%\GameRPC\config.json`.
- Optional *Start with Windows* toggle adds a `HKCU\...\Run` entry.
- Running the exe twice shows an “already running” message (single
  instance, tray icon is under the `^` arrow).

Known limitation: packaged/UWP apps whose window is owned by
`ApplicationFrameHost.exe` (some Store apps) are skipped like other
system shells — pick games/apps that run as their own exe window.
Only your own manually-added entries override the system ignore list.

## Updates

Settings → **Check for updates** queries the latest GitHub Release
(`update::UPDATE_REPO` in `src/update.rs`). If it's newer than the
running version, **Download & install update** fetches the
`GameRPC.exe` release asset, replaces the current exe, and relaunches.

To publish a release (maintainer):

```powershell
# bump `version` in Cargo.toml, then:
cargo build --release
copy target\release\game-rpc.exe GameRPC.exe
git tag v0.3.0
git push origin main --tags
gh release create v0.3.0 GameRPC.exe --title "Game RPC v0.3.0" --generate-notes
```

## Build from source

```powershell
cargo build --release   # -> target\release\game-rpc.exe
cargo test              # name-cleaning unit tests
cargo test -- --ignored # live Steam lookup + foreground-window probe
```

Stack: Rust + egui (eframe) UI, `tray-icon` tray, `discord-rich-presence`
IPC, Win32 foreground detection (`windows` crate), `ureq` for Steam art.
Release profile uses LTO + strip for size.
