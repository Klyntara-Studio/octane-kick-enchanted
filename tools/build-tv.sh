#!/bin/sh
# Copied from octane-twitch tools/build-tv.sh @707dd4c
# Cross-build the TV app, strip it and package the ipk into out/ipk/.
# Needs: rustup target armv7-unknown-linux-gnueabi, python -m pip install ziglang==0.13.0
set -e
cd "$(dirname "$0")/.."
export PATH="$HOME/.cargo/bin:$PATH"
# Local settings (tools/local.env, git-ignored): an optional CARGO_TARGET_DIR (on Windows an ASCII path helps when the
# user folder has accents: mingw/rust dislike non-ASCII paths).
[ -f tools/local.env ] && . ./tools/local.env
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-target}"
# Linux/macOS: use the .sh twins of the Windows .cmd compiler shims set in .cargo/config.toml.
case "$(uname -s)" in
    MINGW*|MSYS*|CYGWIN*) ;;
    *)
        chmod +x tools/zig-cc-armv7.sh tools/zig-ar.sh
        export CARGO_TARGET_ARMV7_UNKNOWN_LINUX_GNUEABI_LINKER="$PWD/tools/zig-cc-armv7.sh"
        export CC_armv7_unknown_linux_gnueabi="$PWD/tools/zig-cc-armv7.sh"
        export AR_armv7_unknown_linux_gnueabi="$PWD/tools/zig-ar.sh"
        ;;
esac
# Optional cargo features for test builds, e.g. OK_FEATURES=ok-app/test-hooks or ok-app/test-hooks,ok-app/say-hook (never for a release).
ED="${OK_EDITION:-stable}"   # stable | experimental (OK_EDITION=experimental sh tools/build-tv.sh)
FEATS="$OK_FEATURES"
[ "$ED" = "experimental" ] && FEATS="${FEATS:+$FEATS,}ok-app/experimental"
F="${FEATS:+--features $FEATS}"
# Fail on a build error (never package the previous binary).
cargo build -q --release -p ok-app -p okctl $F --target armv7-unknown-linux-gnueabi 2>&1 | grep -v -E "soft-float|neon|not stably supported|previously accepted|issue #162235|^\s*\|?\s*$|= note" || true
cargo build -q --release -p ok-app -p okctl $F --target armv7-unknown-linux-gnueabi 2>/dev/null
B="$CARGO_TARGET_DIR/armv7-unknown-linux-gnueabi/release"
# The app's binary name, from the package's appinfo.json ("main"): one place to rename it.
BIN=$(python -c "import json; print(json.load(open('crates/ok-app/pkg/appinfo.json'))['main'])")
mkdir -p out
python -m ziglang objcopy --strip-all "$B/$BIN" out/$BIN-arm
python -m ziglang objcopy --strip-all "$B/okctl" out/okctl-arm
python tools/mkipk.py --edition "$ED" out/$BIN-arm out/ipk

if [ "${OK_DEBUG_IPK:-0}" = "1" ] && [ -z "$OK_FEATURES" ]; then
    cargo build -q --release -p ok-app --features ok-app/debug-log --target armv7-unknown-linux-gnueabi 2>&1 | grep -v -E "soft-float|neon|not stably supported|previously accepted|issue #162235|^\s*\|?\s*$|= note" || true
    cargo build -q --release -p ok-app --features ok-app/debug-log --target armv7-unknown-linux-gnueabi 2>/dev/null
    python -m ziglang objcopy --strip-debug "$B/$BIN" out/$BIN-debug-arm
    size_bytes=$(wc -c < out/$BIN-debug-arm)
    if [ "$size_bytes" -gt 6291456 ]; then
        python -m ziglang objcopy --strip-all "$B/$BIN" out/$BIN-debug-arm
    fi
    python tools/mkipk.py --suffix debug --no-manifest out/$BIN-debug-arm out/ipk
fi
