#!/usr/bin/env python3
"""Sign in to Kick from THIS computer and install the sign-in on the TV (no phone needed).

Run it where you have a web browser (for example the desktop of your VPS through KasmVNC). It does the same official
Kick OAuth sign-in (PKCE) the TV app does, but the browser and the code catcher are both on this computer, then it
copies the result to the TV's app folder over SSH. Octane renews the sign-in by itself afterwards.

  python3 tools/kick-login.py                 # asks for your Client ID / Client Secret, opens the browser
  python3 tools/kick-login.py --out ./result  # only write the two files here (no TV)

Needs: Python 3 (standard library only). Your Client Secret is asked without echo and goes only to Kick and to the TV.
"""
import argparse, base64, getpass, hashlib, http.server, json, os, secrets, shlex, subprocess, sys, threading, time
import urllib.error, urllib.parse, urllib.request, webbrowser

AUTH_URL = os.environ.get("KICK_AUTH_URL", "https://id.kick.com/oauth/authorize")
TOKEN_URL = os.environ.get("KICK_TOKEN_URL", "https://id.kick.com/oauth/token")
USERS_URL = os.environ.get("KICK_USERS_URL", "https://api.kick.com/public/v1/users")
SCOPES = "user:read channel:read chat:write"
DEFAULT_REDIRECT = "https://klyntara-studio.github.io/octane-kick-enchanted/callback.html"
DEFAULT_SSH = "ssh -p 2222 -i ~/.ssh/webos_tv -o IdentitiesOnly=yes root@127.0.0.1"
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


def install_on_tv(ssh_cmd, data_dir, files, owner=None):
    """Copies the files into the app's data folder on the TV, owned by the user the app runs as (so it can read AND
    renew them). That user is read from a file the app already owns there (kick-app.json, prefs.json...), or --owner."""
    pick = owner or ""
    for name, content in files.items():
        remote = (f'D={shlex.quote(data_dir)}; mkdir -p "$D" && O={shlex.quote(pick)}; '
                  'if [ -z "$O" ]; then for f in kick-app.json prefs.json history.json; do '
                  '[ -f "$D/$f" ] && O=$(ls -ln "$D/$f" | awk \'{print $3":"$4}\') && break; done; fi; '
                  '[ -n "$O" ] || O=$(ls -ldn "$D" | awk \'{print $3":"$4}\'); '
                  f'cat > "$D/{name}.new" && chown "$O" "$D" "$D/{name}.new" && chmod 600 "$D/{name}.new" && mv -f "$D/{name}.new" "$D/{name}"')
        r = subprocess.run(shlex.split(ssh_cmd, posix=True) + [remote], input=json.dumps(content).encode(), capture_output=True)
        if r.returncode != 0:
            sys.exit(f"Could not copy {name} to the TV: {r.stderr.decode(errors='replace').strip()}")


def main():
    ap = argparse.ArgumentParser(description="Sign in to Kick here and install the sign-in on the TV.")
    ap.add_argument("--client-id")
    ap.add_argument("--redirect-uri", default=DEFAULT_REDIRECT)
    ap.add_argument("--ssh", default=DEFAULT_SSH, help="how to reach the TV (default: %(default)s)")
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
    files = build_files(tokens, login)

    if a.out:
        os.makedirs(a.out, exist_ok=True)
        for name, content in files.items():
            p = os.path.join(a.out, name)
            fd = os.open(p, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
            with os.fdopen(fd, "w") as f:
                json.dump(content, f)
        print(f"Signed in as {login}. Files written in {a.out}")
        return
    data_dir = a.data_dir or f"/media/developer/apps/usr/palm/applications/{a.app_id}/data"
    install_on_tv(a.ssh, data_dir, files, a.owner)
    print(f"Signed in as {login}. Installed on the TV: close Octane and open it again.")


if __name__ == "__main__":
    main()
