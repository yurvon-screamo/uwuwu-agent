#!/usr/bin/env python3
"""OAuth-флоу стенда (#2318 S2): DCR -> login -> consent -> token.

Использование: oauth_token.py BASE_URL PASSWORD [CLIENT_NAME]
BASE_URL — http://127.0.0.1:<port> живого стендового сервера с секцией
[oauth]. CLIENT_NAME (#2682) — необязательное имя DCR-регистрации:
снимок автора гейта берёт его; фаза 5 именует мока фабричным клиентом.
Печатает access_token в stdout; любой отказ — stderr + exit 1.
Сжатая копия флоу Rust-харнеса (tests/common/stand.rs) для shell-стендов:
сервер стенда получает свой [oauth] через stand_append_oauth_section.
"""
import base64
import hashlib
import html
import json
import re
import sys
import urllib.error
import urllib.parse
import urllib.request

CALLBACK = "http://localhost:8787/callback"
VERIFIER = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return None


opener = urllib.request.build_opener(NoRedirect)


def request(method, url, data=None, headers=None, form=False):
    body = None
    hdrs = dict(headers or {})
    if data is not None:
        if form:
            body = urllib.parse.urlencode(data).encode()
            hdrs["Content-Type"] = "application/x-www-form-urlencoded"
        else:
            body = json.dumps(data).encode()
            hdrs["Content-Type"] = "application/json"
    req = urllib.request.Request(url, data=body, headers=hdrs, method=method)
    try:
        with opener.open(req, timeout=10) as resp:
            return resp.status, resp.headers, resp.read().decode()
    except urllib.error.HTTPError as e:
        return e.code, e.headers, e.read().decode()


def hidden(page, name):
    m = re.search(r'name="%s" value="([^"]*)"' % re.escape(name), page)
    if not m:
        raise SystemExit(f"поле {name} не найдено на странице")
    return html.unescape(m.group(1))


def main():
    base, password = sys.argv[1].rstrip("/"), sys.argv[2]
    client_name = sys.argv[3] if len(sys.argv) > 3 else None

    register_body = {
        "redirect_uris": [CALLBACK],
        "grant_types": ["authorization_code", "refresh_token"],
        "token_endpoint_auth_method": "none",
    }
    if client_name:
        register_body["client_name"] = client_name
    status, _, body = request("POST", f"{base}/register", register_body)
    if status != 201:
        raise SystemExit(f"DCR: статус {status}: {body}")
    client_id = json.loads(body)["client_id"]

    challenge = base64.urlsafe_b64encode(
        hashlib.sha256(VERIFIER.encode()).digest()).rstrip(b"=").decode()
    auth_url = f"{base}/authorize?" + urllib.parse.urlencode({
        "response_type": "code",
        "client_id": client_id,
        "redirect_uri": CALLBACK,
        "code_challenge": challenge,
        "code_challenge_method": "S256",
        "resource": f"{base}/mcp",
        "scope": "mcp:tools",
    })

    status, headers, _ = request("GET", auth_url)
    login_url = headers.get("Location")
    if status not in (302, 303) or not login_url:
        raise SystemExit(f"authorize: статус {status}, нет redirect на логин")
    login_url = urllib.parse.urljoin(base + "/", login_url)

    status, _, page = request("GET", login_url)
    if status != 200:
        raise SystemExit(f"страница логина: статус {status}")
    nonce, nxt = hidden(page, "nonce"), hidden(page, "next")

    status, headers, _ = request("POST", f"{base}/oauth/login", {
        "next": nxt, "nonce": nonce, "password": password,
    }, form=True)
    set_cookie = headers.get("Set-Cookie", "")
    cookie = set_cookie.split(";")[0] if set_cookie else ""
    if status not in (302, 303) or not cookie:
        raise SystemExit(f"логин: статус {status}, нет сессионной куки")

    status, _, page = request("GET", auth_url, headers={"Cookie": cookie})
    if status != 200:
        raise SystemExit(f"страница согласия: статус {status}")
    csrf, return_to = hidden(page, "csrf_token"), hidden(page, "return_to")

    status, headers, _ = request("POST", f"{base}/oauth/consent", {
        "csrf_token": csrf, "return_to": return_to, "action": "allow",
    }, headers={"Cookie": cookie}, form=True)
    back = headers.get("Location")
    if status not in (302, 303) or not back:
        raise SystemExit(f"consent: статус {status}, нет redirect")

    status, headers, _ = request(
        "GET", urllib.parse.urljoin(base + "/", back),
        headers={"Cookie": cookie})
    redirect = headers.get("Location", "")
    params = urllib.parse.parse_qs(urllib.parse.urlparse(redirect).query)
    code = params.get("code", [None])[0]
    if status not in (302, 303) or not code:
        raise SystemExit(f"authorize после согласия: статус {status}, нет code")

    status, _, body = request("POST", f"{base}/token", {
        "grant_type": "authorization_code",
        "code": code,
        "client_id": client_id,
        "redirect_uri": CALLBACK,
        "code_verifier": VERIFIER,
        "resource": f"{base}/mcp",
    }, form=True)
    if status != 200:
        raise SystemExit(f"token: статус {status}: {body}")
    token = json.loads(body).get("access_token")
    if not token:
        raise SystemExit("token без access_token")
    print(token)


if __name__ == "__main__":
    main()
