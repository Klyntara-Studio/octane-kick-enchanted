#!/bin/sh
# Copied from octane-twitch tools/tv/deploy.sh @707dd4c
# Fast loop: replace the installed binary (rename works while it runs) and relaunch with params.
# usage (on the PC): sh tools/tv/deploy.sh '{"fake_break":"25:20"}'
set -e
cd "$(dirname "$0")/../.."
# Local settings (tools/local.env, git-ignored): TV_HOST, CARGO_TARGET_DIR.
[ -f tools/local.env ] && . ./tools/local.env
: "${TV_HOST:?set TV_HOST (the TV ssh host) in tools/local.env}"
D=/media/developer/apps/usr/palm/applications/io.github.klyntara.octane.kick.enchanted
scp -q -O out/octane-kick-arm "$TV_HOST":$D/octane-kick.new 2>/dev/null
P=$(printf '%s' "${1:-{\}}" | sed 's/"/\\"/g')
ssh -tt -o BatchMode=yes "$TV_HOST" "luna-send -n 1 -w 5000 luna://com.webos.applicationManager/closeByAppId '{\"id\":\"io.github.klyntara.octane.kick.enchanted\"}' >/dev/null; sleep 1; chmod 755 $D/octane-kick.new; mv -f $D/octane-kick.new $D/octane-kick; md5sum $D/octane-kick; luna-send -n 1 -w 5000 luna://com.webos.applicationManager/launch \"{\\\"id\\\":\\\"io.github.klyntara.octane.kick.enchanted\\\",\\\"params\\\":$P}\"; exit" 2>&1 | grep -v -i "quantum\|vulnerable\|upgraded\|closed"
