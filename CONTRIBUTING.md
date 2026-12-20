# Contributing to Octane for Kick

Thanks for helping. This is a small project run by one person in their spare time, so please be patient with
replies. The most useful things you can send, from easiest to hardest:

1. **A report from your TV.** Octane for Kick has only been tested on webOS 10.3 (an LG C5). Telling us whether it
   works on your model, even with a single line, helps a lot.
2. **A bug report** with steps to reproduce it.
3. **An idea** for something the app should do.
4. **A pull request.**

## Reporting a bug or a TV

[Open an issue](../../issues/new/choose) and pick the bug report form. Please include:

- your TV model and webOS version (in the TV's settings, under About This TV or TV Information),
- the Octane for Kick version (shown at the bottom of Settings),
- whether the TV is rooted (Homebrew Channel) or in Developer Mode,
- what you did, what you expected and what happened instead,
- if you can reach the TV over SSH, the logs (see [Collecting logs](#collecting-logs) below).

Before opening one, have a quick look at the [open issues](../../issues) in case it is already reported.

### Collecting logs

Signed stream addresses are never logged, though the channels you opened appear (remove them if you prefer).

**Rooted TV (Homebrew Channel / root SSH):**

```sh
tail -n 120 /tmp/octane-kick-enchanted/app.log
cat /tmp/octane-kick-enchanted/status.json
```

**Developer Mode (unrooted TV, `prisoner` SSH or `ares-shell`):**

webOS runs Developer Mode apps inside a jail with a private `/tmp`, so `/tmp/octane-kick-enchanted/` is not visible from the
shell. Loopback (`127.0.0.1`) is shared, so the **`-debug.ipk`** build can serve its log there. It uses the same app
ID, so installing it over the normal build keeps your settings and favorites, and it shows `(debug)` in
Settings › Version. Build it with `OK_DEBUG_IPK=1 sh tools/build-tv.sh` (see the README) or take it from a release
that attaches it, then:

```sh
curl -s http://127.0.0.1:8089/debug/status
curl -s http://127.0.0.1:8089/debug/log
```

(If port 8089 is busy, it takes the next free one up to 8098.) Reinstall the normal `.ipk` when you are done
troubleshooting.

## Proposing a feature

Open an issue first and describe what you would like and why. Octane for Kick shares its interface with
[Octane for Twitch](https://github.com/andreswhr/octane-twitch), so a feature that fits both apps is the easiest to
accept. Talking about it before writing code saves you from work that may not fit.

## Sending a pull request

1. **Fork** the repository on GitHub and clone your fork.
2. Create a branch for your change: `git switch -c fix-chat-scroll`.
3. Make the change, keeping it small and focused on one thing.
4. Build and test (see below), ideally on a real TV.
5. Push the branch to your fork and open a pull request against `main`. Describe what changes, why, and how you
   tested it (TV model, webOS version).

Small fixes (typos, docs, an obvious bug) can go straight to a pull request without an issue.

### Building and testing

The README's [Build](README.md#build) section lists the tools. In short:

```sh
cargo test -p ok-core          # the platform-free core: runs on any PC
sh tools/build-tv.sh           # cross-builds the TV app and packages the .ipk into out/ipk/
```

The cross-build currently works from Windows only (the linker wrappers are `.cmd` files). A Linux variant is welcome.

To try a change on your TV, install the `.ipk` once, then push new builds over SSH:

```sh
TV_HOST=<ssh-host> sh tools/tv/deploy.sh '{}'
TV_HOST=<ssh-host> sh tools/tv/deploy.sh '{"channel":"<slug>","mute":true}'
```

The README lists more launch parameters. CI runs the core tests and builds the `.ipk` on every pull request.

### Code guidelines

- **Logic that does not need the TV goes in `ok-core`**, with a test. `ok-app` cannot run its tests on a PC, so
  parsing, decisions and state machines belong in the core.
- **Code, comments, commit messages and interface texts are in English.**
- **Interface texts** stay the same as in Octane for Twitch where the screen is the same, rather than new wording.
- **Keep it simple**: no new dependency for a few lines of code, and no new library on the TV
  (`ci/expected-dt-needed.txt` lists the only ones allowed).
- **No personal data** in the repository: no local paths, hosts, IP addresses, tokens or account names. Test fixtures
  made from real Kick answers must be anonymized (made-up users, channels and ids, `REDACTED` for signed addresses).
- **Never log signed stream addresses** (the live `token=` and the VOD `init=`).

Using AI tools to help write code is fine, as long as you understand the change and have tested it.

## License

Octane for Kick is licensed under [GPL-3.0-only](LICENSE). By sending a contribution, you agree that it is released
under the same license. If you copy code or assets from another project, check that its license allows it and say so
in the pull request, so it can be credited in the README.
