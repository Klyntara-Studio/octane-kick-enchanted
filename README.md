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
> This fork, maintained by Klyntara Studio, adds Kick sign-in, writing in chat and replying to messages. Predictions,
> polls and channel points are planned for a separate experimental edition. It stays open source under the same
> license (GPL-3.0-only).

> [!IMPORTANT]
> **Watching needs no account. Signing in (to write in chat) needs all of this, so check it before you start:**
> 1. A Kick account with **two-factor authentication (authenticator app)** turned on.
> 2. **Your own Kick developer app** (free, a few minutes). No shared app or secret ships with this project.
> 3. A **rooted TV with SSH access**, and a computer with Python 3 to copy your app to it (once).
>
> See [Signing in to Kick](#signing-in-to-kick-enchanted).

**No release is published yet for this fork: build it from source (see [Build](#build)).** [Changelog](CHANGELOG.md)

## Features

- **Live streams, past broadcasts and clips**: live playback straight from Kick, past broadcasts with a seek bar and
  resume position, clips, quality selector (Auto and each variant) with a remembered preference, and an in-app
  Picture-in-Picture mini-player (webOS 5+) to keep watching while you browse.
- **Live rewind**: press Left on a live stream to go back into the broadcast's recording, with its own seek bar;
  moving to the end returns to live. A broadcast that is still being recorded can also be opened from its card on the
  channel page.
- **Chat**: live chat (write and reply when signed in) and synchronized chat replay on past broadcasts, with Kick emotes (static and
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

This fork has no published release yet, so build the `.ipk` yourself (see [Build](#build)) and install it with the LG
webOS CLI or webOS Dev Manager:

```sh
sh tools/build-tv.sh
ares-install --device <your-tv> out/ipk/io.github.klyntara.octane.kick.enchanted_0.1.0_arm.ipk
```

## Setup

Watching works without a Kick account. To write in chat, see [Signing in to Kick](#signing-in-to-kick-enchanted).
Everything else is in **Settings** (the gear pill in the top bar). Settings, favorites, history and the sign-in are
stored only on the TV.

## Compatibility

Tested only on **webOS 10.3** (LG C5). Earlier webOS versions should be close; reports from other models are very
welcome.

## Privacy

There are no servers, analytics, crash reports or tracking of my own. The app talks to:

- **Kick**: streams, videos, clips, channel pages, emotes and chat.
- **jsDelivr**: emoji images (Twemoji).
- **GitHub**: when Settings › Updates checks for a new release, and the static sign-in page (GitHub Pages) that hands
  the sign-in code back to your TV or computer.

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

Signing in lets you write and reply in chat. It uses Kick's official OAuth, and every user brings their own Kick
developer app, so no secret is shared in this open source project. Tested on a rooted LG TV (webOS 6.0); Developer
Mode without root has not been tested.

### 1. Create your Kick app (once)

1. In your Kick account, turn on **two-factor authentication with an authenticator app** (Kick requires it to create
   a developer app).
2. Open <https://kick.com/settings/developer> and create an app:
   - **Name and description**: anything you like (for example "Octane on my TV").
   - **Redirect URL**, exactly: `https://klyntara-studio.github.io/octane-kick-enchanted/callback.html`
   - **Webhooks**: off.
   - **Scopes**: *Read user information*, *Read channel information* and *Write to chat feed*.
3. Keep the **Client ID** and **Client Secret** at hand. Never publish the secret.

### 2. Give your app to the TV (once)

Open Octane on the TV and leave it open. Then, on a computer that can reach the TV over SSH, inside this repository:

```sh
python3 tools/kick-login.py --setup-only --ssh "ssh root@YOUR_TV_IP"
```

It asks for the Client ID and Secret (the secret is not shown while you type) and writes them on the TV.

### 3. Sign in

It stays signed in and renews itself. Pick one:

- **With a phone** (same Wi-Fi as the TV): on the TV open **Settings › Sign In** and scan the QR code, or type the
  address shown under it in the phone's browser.
- **Without a phone**: on a computer with a web browser run the command below. It does step 2 and signs in at once.
  ```sh
  python3 tools/kick-login.py --ssh "ssh root@YOUR_TV_IP"
  ```
  Then close Octane and open it again.

For the experimental edition add `--app-id io.github.klyntara.octane.kick.enchanted.experimental`.

If chat says your sign-in expired, sign in again the same way. Reinstalling may remove the files; repeat step 2.
