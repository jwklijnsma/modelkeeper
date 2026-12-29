"""Single sign-on over real HTTP: the panel against a small OpenID Connect provider.

    cargo build && python3 tests/test_sso.py

Only the standard library is needed. MK_PANEL_BINARY overrides the program to test.
"""

import base64
import hashlib
import http.cookiejar
import http.server
import json
import os
import socket
import subprocess
import tempfile
import threading
import time
import unittest
import urllib.error
import urllib.parse
import urllib.request

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
BINARY = os.environ.get("MK_PANEL_BINARY", os.path.join(ROOT, "target/debug/modelkeeper"))


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def b64(data):
    return base64.urlsafe_b64encode(data).rstrip(b"=").decode()


class Provider(http.server.BaseHTTPRequestHandler):
    """Signs everybody in as `user`. `token` changes the claims of the ID token."""

    user = {}
    token = {}
    codes = {}
    problems = []

    def log_message(self, *args):
        pass

    def answer(self, status, body=None, headers=()):
        data = json.dumps(body).encode() if body is not None else b""
        self.send_response(status)
        for name, value in (("Content-Type", "application/json"), ("Content-Length", str(len(data))), *headers):
            self.send_header(name, value)
        self.end_headers()
        self.wfile.write(data)

    def do_GET(self):
        url = urllib.parse.urlsplit(self.path)
        query = dict(urllib.parse.parse_qsl(url.query))
        if url.path == "/app/.well-known/openid-configuration":
            self.answer(200, {"issuer": ISSUER, "authorization_endpoint": BASE + "/authorize",
                              "token_endpoint": BASE + "/token", "userinfo_endpoint": BASE + "/userinfo"})
        elif url.path == "/authorize":
            wanted = {"client_id": "modelkeeper", "response_type": "code", "code_challenge_method": "S256",
                      "redirect_uri": PANEL + "/auth/callback"}
            Provider.problems += [f"{k}={query.get(k)}" for k, v in wanted.items() if query.get(k) != v]
            code = os.urandom(8).hex()
            Provider.codes[code] = query["code_challenge"]
            back = urllib.parse.urlencode({"code": code, "state": query["state"]})
            self.answer(302, headers=[("Location", f"{query['redirect_uri']}?{back}")])
        elif url.path == "/userinfo" and self.headers.get("Authorization") == "Bearer at":
            self.answer(200, Provider.user)
        else:
            self.answer(404)

    def do_POST(self):
        form = dict(urllib.parse.parse_qsl(self.rfile.read(int(self.headers["Content-Length"])).decode()))
        challenge = b64(hashlib.sha256(form.get("code_verifier", "").encode()).digest())
        if form.get("client_secret") != "s3cret" or Provider.codes.pop(form.get("code"), None) != challenge:
            return self.answer(400, {"error": "invalid_grant"})
        claims = {"iss": ISSUER, "aud": "modelkeeper", "sub": Provider.user["sub"],
                  "exp": int(time.time()) + 300, **Provider.token}
        token = ".".join([b64(b'{"alg":"none"}'), b64(json.dumps(claims).encode()), ""])
        self.answer(200, {"access_token": "at", "token_type": "Bearer", "expires_in": 300, "id_token": token})


class SingleSignOn(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.dir = tempfile.TemporaryDirectory()
        cls.env = {
            **os.environ, "NO_PROXY": "*", "no_proxy": "*", "APP_ENV": "local", "APP_DEBUG": "false", "APP_URL": PANEL,
            "APP_KEY": "base64:" + base64.b64encode(os.urandom(32)).decode(), "SERVER_HOST": "127.0.0.1",
            "SERVER_PORT": PANEL.rsplit(":", 1)[1], "DB_CONNECTION": "sqlite", "SESSION_DRIVER": "database",
            "DATABASE_URL": f"sqlite://{cls.dir.name}/db.sqlite?mode=rwc", "CACHE_STORE": "database",
            "MK_REGISTRY_TOKEN": "test-token-0123456789abcdef", "MK_REGISTRY_URL": "http://127.0.0.1:9",
            "MK_REQUIRE_2FA": "true", "MK_OIDC_ISSUER": ISSUER, "MK_OIDC_CLIENT_ID": "modelkeeper",
            "MK_OIDC_CLIENT_SECRET": "s3cret", "MK_OIDC_ADMIN_GROUPS": "admins", "MK_OIDC_ALLOWED_GROUPS": "admins",
            "MK_OIDC_LINK_BY_EMAIL": "true", "MK_ADMIN_PASSWORD": "correct-horse-battery",
        }
        for command in (["migrate", "--force"], ["modelkeeper:user", "admin@example.com"]):
            subprocess.run([BINARY, *command], cwd=ROOT, env=cls.env, check=True, capture_output=True)
        cls.log = open(os.path.join(cls.dir.name, "log"), "w+")
        cls.panel = subprocess.Popen([BINARY], cwd=ROOT, env=cls.env, stdout=cls.log, stderr=cls.log)
        for _ in range(100):
            try:
                urllib.request.urlopen(PANEL + "/up", timeout=1)
                return
            except OSError:
                time.sleep(0.1)
        raise RuntimeError("the panel does not start")

    @classmethod
    def tearDownClass(cls):
        cls.panel.terminate()
        cls.panel.wait()
        cls.log.close()
        cls.dir.cleanup()

    def setUp(self):
        Provider.user = {"sub": "eva", "name": "Eva", "email": "admin@example.com", "email_verified": False,
                         "groups": ["admins"]}
        Provider.token = {}
        Provider.problems = []
        self.browser = urllib.request.build_opener(
            urllib.request.ProxyHandler({}), urllib.request.HTTPCookieProcessor(http.cookiejar.CookieJar()))

    def get(self, path):
        try:
            with self.browser.open(PANEL + path, timeout=10) as answer:
                return answer.status, answer.url, answer.read().decode()
        except urllib.error.HTTPError as error:
            return error.code, error.url, error.read().decode()

    def test_the_whole_way(self):
        self.assertIn("/auth/login", self.get("/login")[2])
        self.get("/auth/login")
        self.assertEqual(Provider.problems, [])
        # The administrator that was there before, linked by address, without a second factor here.
        status, url, page = self.get("/users")
        self.assertEqual((status, url), (200, PANEL + "/users"))
        self.assertEqual(page.count("admin@example.com</td>"), 1)

    def test_groups_from_the_token(self):
        Provider.token = {"groups": Provider.user.pop("groups")}
        self.get("/auth/login")
        self.assertEqual(self.get("/users")[0], 200)

    def refused(self):
        self.get("/auth/login")
        self.assertEqual(self.get("/users")[1], PANEL + "/login")

    def test_a_token_of_another_issuer(self):
        Provider.token = {"iss": "https://evil.example"}
        self.refused()

    def test_a_token_for_another_client(self):
        Provider.token = {"aud": "grafana"}
        self.refused()

    def test_a_token_of_another_user(self):
        Provider.token = {"sub": "mallory"}
        self.refused()

    def test_somebody_outside_the_groups(self):
        Provider.user = {**Provider.user, "sub": "bob", "email": "bob@example.com", "groups": ["others"]}
        self.refused()

    def test_an_answer_nobody_asked_for(self):
        self.assertIn("Please sign in again", self.get("/auth/callback?code=x&state=y")[2])


if __name__ == "__main__":
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Provider)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    BASE = f"http://127.0.0.1:{server.server_port}"
    ISSUER = BASE + "/app/"
    PANEL = f"http://127.0.0.1:{free_port()}"
    unittest.main()
