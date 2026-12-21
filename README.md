<p align="center">
  <img src="art/octane-kick-1024.png" alt="Octane for Kick Enchanted logo" width="140">
</p>

<h1 align="center">Octane for Kick Enchanted</h1>

<p align="center">
  <a href="https://github.com/Klyntara-Studio/octane-kick-enchanted/releases/latest"><img alt="Latest release" src="https://img.shields.io/github/v/release/Klyntara-Studio/octane-kick-enchanted?color=22C55E"></a>
  <a href="LICENSE"><img alt="License: GPL-3.0" src="https://img.shields.io/badge/license-GPL--3.0-blue"></a>
  <img alt="Platform: LG webOS" src="https://img.shields.io/badge/platform-LG%20webOS-555555">
  <img alt="Made with Rust" src="https://img.shields.io/badge/made%20with-Rust-B7410E?logo=rust&logoColor=white">
</p>

Native Kick client for LG webOS TVs, written in Rust with SDL2 and OpenGL ES 2.0 (no browser or WebView). Part of
the Octane family of players, alongside [Octane for Twitch](https://github.com/andreswhr/octane-twitch): the same
interface, ported to Kick.

> Unofficial project. Not affiliated with, endorsed by, or sponsored by Kick or LG.

> **Octane for Kick Enchanted** is a fork of [Octane for Kick](https://github.com/andreswhr/octane-kick) by
> [andreswhr](https://github.com/andreswhr), who is the original author and owns the main credit for this project.
> This fork, maintained by Klyntara Studio, only adds Kick sign-in, writing in chat, predictions and polls, and
> channel points. It stays open source under the same license (GPL-3.0-only).

**Latest release: [v0.1.0](https://github.com/Klyntara-Studio/octane-kick-enchanted/releases/tag/v0.1.0)** · [All releases](https://github.com/Klyntara-Studio/octane-kick-enchanted/releases) · [Changelog](CHANGELOG.md)

## Features

- **Live streams, past broadcasts and clips**: live playback straight from Kick, past broadcasts with a seek bar and
  resume position, clips, quality selector (Auto and each variant) with a remembered preference, and an in-app
  Picture-in-Picture mini-player (webOS 5+) to keep watching while you browse.
- **Live rewind**: press Left on a live stream to go back into the broadcast's recording, with its own seek bar;
  moving to the end returns to live. A broadcast that is still being recorded can also be opened from its card on the
  channel page.
- **Chat**: read-only live chat and synchronized chat replay on past broadcasts, with Kick emotes (static and
  animated), badges and Twemoji. Side-by-side or overlay layout, position, size, background, timestamps and message
  fade are set in Settings › Live Chat.
- **Mature content warning**: channels and videos Kick marks as mature ask before playing (off by default; turn it on
  in Settings).
- **Favorites and watch history**: local Favorites (Continue Watching, Live Now, All Favorites, Latest Broadcasts),
  kept only on the TV. Hold OK on a channel tile to add or remove a favorite, reorder favorites or remove an entry
  from history.
- **Browse and Search**: Home with popular streams and a row in your language, categories, channel pages (live or
  latest video, past broadcasts, clips) and Search (3 letters or more) with the on-screen keyboard.
- **Settings and input**: start page, accent color, UI language (English, Spanish, French and Russian), button style,
  history options; D-pad remotes and the LG Magic Remote pointer and scroll wheel. The TV's screensaver stays away
  while a video plays.
- **Debug build**: an optional `-debug` package logs the player's events and serves the log and the app's status on
  the TV itself, for bug reports (see [Debug build](#debug-build)).

## Screenshots

| | |
|---|---|
| ![Home: popular live streams and a row in your language](docs/screenshots/home.jpg) | ![Browse: categories by viewers](docs/screenshots/browse.jpg) |
| **Home** | **Browse** |
| ![A channel page with its live stream](docs/screenshots/channel.jpg) | ![A channel's past videos and clips](docs/screenshots/channel-videos.jpg) |
| **Channel page** | **Past videos and clips** |
| ![A live stream with its overlay and the chat beside it](docs/screenshots/live-chat.jpg) | ![A past broadcast with its seek bar and chat replay](docs/screenshots/vod.jpg) |
| **Live stream and chat** | **Past broadcast and chat replay** |
| ![Settings](docs/screenshots/settings.jpg) | ![Live Chat settings with example messages](docs/screenshots/chat-settings.jpg) |
| **Settings** | **Live Chat settings** |
| ![The mature content warning](docs/screenshots/mature-warning.jpg) | |
| **Mature content warning** | |

## Install

### From the Homebrew Channel (recommended)

On a TV with the [webOS Homebrew Channel](https://github.com/webosbrew/webos-homebrew-channel):

1. Open the Homebrew Channel, go to **Settings** (⚙) › **Add repository** and paste:
   ```text
   https://raw.githubusercontent.com/Klyntara-Studio/octane-kick-enchanted/main/homebrew-repository.json
   ```
2. Go back to the app list and install **Octane for Kick Enchanted**. If it does not show up, press the reload button next to
   the gear.

Updates then show up in the Homebrew Channel, and in the app's **Settings › Updates**.

### From the `.ipk`

1. Download `io.github.klyntara.octane.kick.enchanted_0.1.0_arm.ipk` from the
   [v0.1.0 release](https://github.com/Klyntara-Studio/octane-kick-enchanted/releases/tag/v0.1.0).
2. Install it with one of these:
   - **webOS Homebrew Channel** or **webOS Dev Manager**: install the `.ipk` directly on a rooted or Developer Mode TV.
   - **LG webOS CLI** (`ares-*`, TV in Developer Mode): register the TV once with `ares-setup-device`, check it with
     `ares-device --device-list`, then:
     ```sh
     ares-install --device <your-tv> io.github.klyntara.octane.kick.enchanted_0.1.0_arm.ipk
     ```
3. Open **Octane for Kick Enchanted** from the TV's launcher.

To update, open **Settings › Updates** (Homebrew Channel TVs): it finds the newest release and installs it after
asking. Otherwise, install the new `.ipk` over the old one.

## Setup

There is nothing to sign in to: in 0.1 the app works without a Kick account, so there is no Following list and chat is
read-only. Everything else is in **Settings** (the gear pill in the top bar): start page, accent color, language,
button style, watch history, mature content warning, remembered quality, Picture-in-Picture on Back, Favorites rows and
Live Chat. Settings, favorites and history are stored only on the TV.

## Compatibility

Tested only on **webOS 10.3** (LG C5). Earlier webOS versions should be close; reports from other models are very
welcome.

## Privacy

There are no servers, analytics, crash reports or tracking of my own. The app talks to:

- **Kick**: streams, videos, clips, channel pages, emotes and chat.
- **jsDelivr**: emoji images (Twemoji).
- **GitHub**: only when Settings › Updates checks for a new release.

## Build

### Requirements

- Rust toolchain with the ARMv7 webOS target:
  ```sh
  rustup target add armv7-unknown-linux-gnueabi
  ```
  On Windows, use the MSVC host toolchain (`rustup default stable-x86_64-pc-windows-msvc`).
- Python with Zig 0.13.0 for cross-linking:
  ```sh
  python -m pip install ziglang==0.13.0
  ```

### Compile and test

```sh
sh tools/build-tv.sh
cargo test -p ok-core
```

`tools/build-tv.sh` builds `out/octane-kick-arm` and the `.ipk` package (with its Homebrew Channel manifest) in
`out/ipk/`. `CARGO_TARGET_DIR` is optional; on Windows, setting it to an ASCII-only path helps if the user directory
contains non-ASCII characters.

### Debug build

```sh
OK_DEBUG_IPK=1 sh tools/build-tv.sh
```

This also writes `..._arm-debug.ipk`: the same app with verbose (scrubbed) player logging and a read-only server on
the TV's `127.0.0.1` (first free port from 8089) with `/debug/log` and `/debug/status`. Signed stream addresses are
never logged.

### Project layout

```text
crates/ok-core    Kick web API, HLS, chat (Centrifugo websocket and REST), favorites, settings   (PC and TV)
crates/okctl      CLI utility for probing channels, streams, chat and replay                    (PC and TV)
crates/ok-app     webOS app: SDL2 + GLES2 UI, exported video window, Luna Service playback      (TV)
tools/            build-tv.sh, mkipk.py, gen-stubs.py, zigcc.py, tv/deploy.sh, helper scripts
art/              the Octane for Kick Enchanted logo and icons
ci/               stub symbol lists and expected DT_NEEDED entries
```

## Testing on a TV

After installing the `.ipk` once, `tools/tv/deploy.sh` pushes the rebuilt binary over SSH and relaunches the app. Set
`TV_HOST` to your TV's SSH host (or put it in `tools/local.env`, see `tools/local.env.example`):

```sh
TV_HOST=<ssh-host> sh tools/tv/deploy.sh
TV_HOST=<ssh-host> sh tools/tv/deploy.sh '{"channel":"<slug>"}'
```

Useful launch parameters:

- `{"channel":"<slug>"}` — open a live stream directly
- `{"video":"<uuid>","login":"<slug>"}` — open a past broadcast directly
- `{"clip":"<id>","login":"<slug>"}` — open a clip directly
- `{"tab":"favorites"}` — open a top-level tab directly
- `{"mute":true}` — mute the app's own media pipeline
- `{"keys":"down,right,ok"}` — replay remote key presses in sequence (requires a test build:
  `OK_FEATURES=ok-app/test-hooks`)

Runtime status and logs are written on the TV to `/tmp/octane-kick-enchanted/status.json` and `/tmp/octane-kick-enchanted/app.log`.

## License and credits

Licensed under **GPL-3.0-only**; see [LICENSE](LICENSE).

Credits and references:

- [Octane for Twitch](https://github.com/andreswhr/octane-twitch) — the app this one is ported from (GPL-3.0)
- [Kick TV for LG webOS](https://github.com/MrViPPer1/kick-tv) — reference for Kick's web endpoints (MIT)
- [ytnative](https://github.com/danzig666/ytnative) — link-only build stubs and IPK packaging
- [plx-native](https://github.com/GLinnik21/plx-native) — upstream basis for ytnative's native webOS media components
- [bolli-twitch](https://github.com/aktiwers/bolli-twitch) — flows, screens and UI strings, through Octane for Twitch (GPL-3.0)
- [Stremio Origin](https://github.com/stremio-origin/webos) — visual style and native GLES2 UI renderer reference (GPL-3.0)
- [Twemoji](https://github.com/jdecked/twemoji) — emoji graphics shown in chat (CC-BY 4.0)
- [Inter](https://github.com/rsms/inter) — bundled UI font (SIL Open Font License 1.1, [crates/ok-app/pkg/LICENSE-Inter.txt](crates/ok-app/pkg/LICENSE-Inter.txt))

## Signing in to Kick (Enchanted)

Signing in lets you write in chat from the TV. It uses Kick's official OAuth, and every user creates their own Kick
developer app, so no secret is shared in this open source project.

**1. Create your Kick app** (once)

1. Turn on **two-factor authentication with an authenticator app** in your Kick account (Kick requires it to create
   a developer app).
2. Create your app at <https://kick.com/settings/developer> with the redirect URL
   `https://klyntara-studio.github.io/octane-kick-enchanted/callback.html` and these scopes: read user information,
   read channel information and write to chat feed.
3. Keep your Client ID and Client Secret private.

**2. Give the app to the TV** (once). Create `kick-app.json` in the app's data folder on the TV
(`/media/developer/apps/usr/palm/applications/io.github.klyntara.octane.kick.enchanted/data/`), owned by the user the
app runs as, with this content:

```json
{"client_id": "YOUR_CLIENT_ID", "client_secret": "YOUR_CLIENT_SECRET",
 "redirect_uri": "https://klyntara-studio.github.io/octane-kick-enchanted/callback.html"}
```

**3. Sign in** (once; it stays signed in and renews itself). Two ways:

- **With a phone**: Settings > Sign In shows a QR code. Scan it with a phone on the same Wi-Fi network as the TV and
  accept the permissions on Kick.
- **Without a phone**: on a computer with a browser (for example your server's desktop) run
  `python3 tools/kick-login.py`. It signs in there and copies the result to the TV over SSH (see `--help` for the
  options, such as `--ssh` and `--owner`).

If chat says your sign-in expired, sign in again the same way.
