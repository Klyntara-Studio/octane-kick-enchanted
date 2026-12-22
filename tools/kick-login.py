#!/usr/bin/env python3
"""Set up and sign in Octane for Kick Enchanted from a computer.

It gives YOUR Kick developer app to the TV (kick-app.json) and, unless --setup-only, signs in here (official Kick
OAuth with PKCE) and copies the sign-in to the TV too. It needs SSH access to the TV (rooted TV).

  python3 tools/kick-login.py --setup-only   # give your app to the TV, then sign in with your phone from the TV
  python3 tools/kick-login.py                # no phone: sign in in this computer's browser

Needs: Python 3 (standard library only). Your Client Secret is asked without echo and goes only to Kick and to the TV.
"""
import argparse, base64, getpass, hashlib, http.server, json, os, secrets, shlex, subprocess, sys, threading, time
import urllib.error, urllib.parse, urllib.request, webbrowser

AUTH_URL = os.environ.get("KICK_AUTH_URL", "https://id.kick.com/oauth/authorize")
TOKEN_URL = os.environ.get("KICK_TOKEN_URL", "https://id.kick.com/oauth/token")
USERS_URL = os.environ.get("KICK_USERS_URL", "https://api.kick.com/public/v1/users")
SCOPES = "user:read channel:read chat:write"
DEFAULT_REDIRECT = "https://klyntara-studio.github.io/octane-kick-enchanted/callback.html"
APP_ID = "io.github.klyntara.octane.kick.enchanted"
UA = "octane-kick-login/1.0"


def b64url(b):
    return base64.urlsafe_b64encode(b).rstrip(b"=").decode()


def http_json(req):
    req.add_header("User-Agent", UA)
    try:
        with urllib.request.urlopen(req, timeout=30) as r:
            return json.loads(r.read().decode())
    except urllib.error.HTTPError as e:
        body = e.read().decode(errors="replace")[:300]
        sys.exit(f"Kick answered {e.code}: {body}")
    except urllib.error.URLError as e:
        sys.exit(f"No connection to Kick: {e.reason}")


def wait_for_code(server, state, timeout):
    """Serves GET /callback?code=..&state=.. on 127.0.0.1 until the right one arrives."""
    got = {}

    class H(http.server.BaseHTTPRequestHandler):
        def log_message(self, *a):
            pass

        def do_GET(self):
            u = urllib.parse.urlparse(self.path)
            q = urllib.parse.parse_qs(u.query)
            ok = u.path == "/callback" and q.get("state", [""])[0] == state and q.get("code", [""])[0]
            body = ("<meta charset=utf-8><body style='font-family:sans-serif;background:#0b0e0f;color:#e8eceb;padding:2rem'>"
                    "<h2 style='color:#53fc18'>Done / Listo</h2><p>You can close this tab. / Ya puedes cerrar esta pesta\u00f1a.</p>"
                    if ok else "not found").encode()
            self.send_response(200 if ok else 404)
            self.send_header("Content-Type", "text/html; charset=utf-8")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)
            if ok:
                got["code"] = q["code"][0]

    server.RequestHandlerClass = H
    server.timeout = 1
    end = time.time() + timeout
    while "code" not in got and time.time() < end:
        server.handle_request()
    if "code" not in got:
        sys.exit("Timed out waiting for the sign-in (10 minutes).")
    return got["code"]


def build_files(tokens, login):
    auth = {
        "access_token": tokens["access_token"],
        "refresh_token": tokens.get("refresh_token", ""),
        "expires_at": int(time.time()) + max(int(tokens.get("expires_in", 3600)), 60),
        "scope": tokens.get("scope", ""),
    }
    return {"kick-auth.json": auth, "token.json": {"token": tokens["access_token"], "login": login}}


# Which user the app runs as, asked of the TV: the running app first, then a file it already owns. A root-owned folder
# tells nothing (files left to root cannot be read by the app), so then the person is asked to open Octane first.
FIND_OWNER = r'''APP=$(dirname "$D")
if [ -z "$O" ]; then for p in /proc/[0-9]*; do case "$(readlink "$p/exe" 2>/dev/null)" in "$APP"/*)
  O=$(awk '/^Uid:/{u=$2} /^Gid:/{g=$2} END{print u":"g}' "$p/status"); break;; esac; done; fi
for f in "$D/prefs.json" "$D/kick-app.json" "$D/history.json" "$D"; do
  [ -n "$O" ] && break; [ -e "$f" ] || continue
  o=$(ls -ldn "$f" | awk '{print $3":"$4}'); [ "${o%:*}" != 0 ] && O=$o
done
[ -n "$O" ] || { echo "Could not tell which user Octane runs as: open Octane on the TV and run this again (or use --owner UID:GID)." >&2; exit 3; }
'''


def install_on_tv(ssh_cmd, data_dir, files, owner=None):
    """Copies the files into the app's data folder on the TV, owned by the user the app runs as (so it can read AND
    renew them)."""
    for name, content in files.items():
        remote = (f'D={shlex.quote(data_dir)}; O={shlex.quote(owner or "")}\n' + FIND_OWNER +
                  f'mkdir -p "$D" && cat > "$D/{name}.new" && chown "$O" "$D" "$D/{name}.new" && '
                  f'chmod 600 "$D/{name}.new" && mv -f "$D/{name}.new" "$D/{name}"')
        r = subprocess.run(shlex.split(ssh_cmd) + [remote],
                           input=json.dumps(content).encode(), capture_output=True)
        if r.returncode != 0:
            sys.exit(f"Could not copy {name} to the TV: {r.stderr.decode(errors='replace').strip()}")


def deliver(a, ssh, data_dir, files):
    """Writes the files on the TV, or into --out."""
    if not a.out:
        install_on_tv(ssh, data_dir, files, a.owner)
        return
    os.makedirs(a.out, exist_ok=True)
    for name, content in files.items():
        fd = os.open(os.path.join(a.out, name), os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
        with os.fdopen(fd, "w") as f:
            json.dump(content, f)
    print(f"Files written in {a.out}")


def main():
    ap = argparse.ArgumentParser(description="Sign in to Kick here and install the sign-in on the TV.")
    ap.add_argument("--client-id")
    ap.add_argument("--redirect-uri", default=DEFAULT_REDIRECT)
    ap.add_argument("--ssh", default=os.environ.get("OCTANE_TV_SSH"),
                    help='SSH command that reaches the TV, e.g. "ssh root@192.168.1.50" (or set OCTANE_TV_SSH; asked if missing)')
    ap.add_argument("--setup-only", action="store_true",
                    help="only give your Kick app to the TV; then sign in from the TV with the QR code or its address")
    ap.add_argument("--app-id", default=APP_ID, help="use ...enchanted.experimental for the experimental edition")
    ap.add_argument("--data-dir", help="the app's data folder on the TV (default: from --app-id)")
    ap.add_argument("--owner", help="UID:GID the app runs as on the TV (default: the owner of its kick-app.json)")
    ap.add_argument("--out", help="only write the files into this folder instead of copying them to the TV")
    ap.add_argument("--no-browser", action="store_true", help="print the address, do not open a browser")
    a = ap.parse_args()

    client_id = a.client_id or input("Client ID: ").strip()
    secret = os.environ.get("KICK_CLIENT_SECRET") or getpass.getpass("Client Secret (hidden): ").strip()
    if not client_id or not secret:
        sys.exit("Client ID and Client Secret are needed.")
    ssh = a.ssh
    if not a.out and not ssh:
        ssh = input('SSH command that reaches your TV (e.g. ssh root@192.168.1.50): ').strip()
        if not ssh:
            sys.exit("The SSH command of the TV is needed (or use --out).")
    data_dir = a.data_dir or f"/media/developer/apps/usr/palm/applications/{a.app_id}/data"
    app_file = {"kick-app.json": {"client_id": client_id, "client_secret": secret, "redirect_uri": a.redirect_uri}}
    if a.setup_only:
        deliver(a, ssh, data_dir, app_file)
        print("Done. Now open Octane on the TV: Settings > Sign In.")
        return

    verifier = b64url(secrets.token_bytes(48))
    server = http.server.HTTPServer(("127.0.0.1", 0), http.server.BaseHTTPRequestHandler)
    port = server.server_address[1]
    # The bridge page (GitHub Pages) hands the code to this address; 127.0.0.1 is this very computer.
    state = f"{b64url(secrets.token_bytes(12))}.{b64url(f'127.0.0.1:{port}'.encode())}"
    url = AUTH_URL + "?" + urllib.parse.urlencode({
        "response_type": "code", "client_id": client_id, "redirect_uri": a.redirect_uri, "scope": SCOPES,
        "code_challenge": b64url(hashlib.sha256(verifier.encode()).digest()), "code_challenge_method": "S256", "state": state,
    }, quote_via=urllib.parse.quote)

    print("\nOpen this address in the browser of THIS computer, sign in to Kick and accept:\n\n" + url + "\n")
    if not a.no_browser:
        threading.Thread(target=webbrowser.open, args=(url,), daemon=True).start()
    print("Waiting for the sign-in (up to 10 minutes)...")
    code = wait_for_code(server, state, 600)

    form = urllib.parse.urlencode({
        "grant_type": "authorization_code", "client_id": client_id, "client_secret": secret,
        "redirect_uri": a.redirect_uri, "code_verifier": verifier, "code": code}).encode()
    tokens = http_json(urllib.request.Request(TOKEN_URL, data=form))
    if "access_token" not in tokens:
        sys.exit("Kick did not return a token.")
    login = "Kick"
    try:
        me = http_json(urllib.request.Request(USERS_URL, headers={"Authorization": "Bearer " + tokens["access_token"]}))
        login = (me.get("data") or [{}])[0].get("name") or login
    except SystemExit:
        pass
    deliver(a, ssh, data_dir, {**app_file, **build_files(tokens, login)})
    print(f"Signed in as {login}. Close Octane on the TV and open it again.")


if __name__ == "__main__":
    main()
