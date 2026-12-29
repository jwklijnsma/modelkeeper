#!/usr/bin/env python3
"""Tests the registry binary from the outside.

OllamaClient below repeats what Ollama does, step by step, from its source: server/auth.go,
server/upload.go, server/download.go and server/images.go. It is strict where Ollama is strict.
(The end-to-end test in tests/e2e uses a real Ollama as well.)

    cargo build && python3 tests/test_registry.py [-v]      needs the package `cryptography`
"""

import base64
import concurrent.futures
import hashlib
import http.client
import http.server
import json
import os
import re
import secrets
import signal
import socket
import subprocess
import tempfile
import threading
import time
import unittest
import urllib.parse

from cryptography.hazmat.primitives import serialization
from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey

BINARY = os.environ.get("MK_BINARY", os.path.join(os.path.dirname(__file__), "../../target/debug/modelkeeper-registry"))
ADMIN = "test-admin-token-0123456789abcdef"
DOCKER_MANIFEST = "application/vnd.docker.distribution.manifest.v2+json"
MANIFEST_LIST = "application/vnd.ollama.manifest.list.v2+json"


def sha(data):
    return "sha256:" + hashlib.sha256(data).hexdigest()


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def request(method, url, body=None, headers=None):
    """One request, no redirects. Returns (status, headers, body)."""
    u = urllib.parse.urlsplit(url)
    c = http.client.HTTPConnection(u.hostname, u.port, timeout=60)
    try:
        c.request(method, u.path + (f"?{u.query}" if u.query else ""), body=body, headers=headers or {})
        r = c.getresponse()
        return r.status, {k.lower(): v for k, v in r.getheaders()}, r.read()
    finally:
        c.close()


class OllamaError(Exception):
    pass


class OllamaClient:
    def __init__(self, part_size=1_000_000):
        self.key = Ed25519PrivateKey.generate()
        raw = self.key.public_key().public_bytes(serialization.Encoding.OpenSSH, serialization.PublicFormat.OpenSSH)
        self.public_key = raw.split()[1].decode()
        self.token = None
        self.part_size = part_size

    def login(self, challenge, host):
        fields = dict(re.findall(r'(\w+)="([^"]*)"', challenge))
        realm = urllib.parse.urlsplit(fields["realm"])
        if realm.netloc != host:
            raise OllamaError(f"realm host {realm.netloc} does not match original host {host}")
        query = [("nonce", secrets.token_urlsafe(16))]
        query += [("scope", s) for s in fields.get("scope", "").split(" ")]
        query += [("service", fields["service"]), ("ts", str(int(time.time())))]
        url = f"{fields['realm']}?{urllib.parse.urlencode(query)}"
        empty = base64.b64encode(hashlib.sha256(b"").hexdigest().encode()).decode()
        signature = base64.b64encode(self.key.sign(f"GET,{url},{empty}".encode())).decode()
        status, _, body = request("GET", url, headers={"Authorization": f"{self.public_key}:{signature}"})
        if status >= 400:
            raise OllamaError(f"{status}: {body.decode()}")
        self.token = json.loads(body)["token"]

    def call(self, method, url, body=None, headers=None):
        """makeRequestWithRetry: one login when the answer is 401."""
        for _ in range(2):
            h = dict(headers or {})
            if self.token:
                h["Authorization"] = f"Bearer {self.token}"
            status, answer, data = request(method, url, body, h)
            if status == 401:
                self.login(answer["www-authenticate"], urllib.parse.urlsplit(url).netloc)
                continue
            if status == 404:
                raise FileNotFoundError(url)
            if status >= 400:
                raise OllamaError(f"{status}: {data.decode()}")
            return status, answer, data
        raise OllamaError("unauthorized: access denied")

    def upload(self, base, repo, blob, mount_from=None):
        digest = sha(blob)
        try:
            self.call("HEAD", f"{base}/v2/{repo}/blobs/{digest}")
            return "exists"
        except FileNotFoundError:
            pass
        query = f"?mount={digest}&from={mount_from}" if mount_from else ""
        status, headers, _ = self.call("POST", f"{base}/v2/{repo}/blobs/uploads/{query}")
        if status == 201:
            return "mounted"
        url = headers["location"]
        assert url.startswith("http"), "Ollama parses this Location without resolving it"
        for offset in range(0, len(blob), self.part_size):
            part = blob[offset:offset + self.part_size]
            content_range = f"{offset}-{offset + len(part) - 1}"
            _, headers, _ = self.call("PATCH", url, part, {"Content-Range": content_range, "X-Redirect-Uploads": "1"})
            url = headers["location"]
        self.call("PUT", f"{url}?digest={digest}&etag=x-1", b"")
        return "uploaded"

    def push(self, base, name, layers, config=None, media_type=DOCKER_MANIFEST):
        repo, tag = name.rsplit(":", 1)
        config = config or b"{}"
        for blob in [*layers, config]:
            self.upload(base, repo, blob)
        manifest = json.dumps({
            "schemaVersion": 2, "mediaType": media_type,
            "config": {"mediaType": "application/vnd.docker.container.image.v1+json", "digest": sha(config), "size": len(config)},
            "layers": [{"mediaType": "application/vnd.ollama.image.model", "digest": sha(b), "size": len(b)} for b in layers],
        }).encode()
        self.call("PUT", f"{base}/v2/{repo}/manifests/{tag}", manifest, {"Content-Type": media_type})
        return manifest

    def download(self, base, repo, digest):
        url = f"{base}/v2/{repo}/blobs/{digest}"
        _, headers, _ = self.call("HEAD", url)
        total = int(headers["content-length"])
        # run(): GET without following, then resp.Location(), which fails without the header.
        c = http.client.HTTPConnection(urllib.parse.urlsplit(url).netloc, timeout=60)
        c.request("GET", urllib.parse.urlsplit(url).path, headers={"Authorization": f"Bearer {self.token}"} if self.token else {})
        r = c.getresponse()
        assert r.status == 200, r.status
        location = r.getheader("Location")
        c.close()  # Ollama does not read this body
        if not location:
            raise OllamaError("http: no Location header in response")
        direct = urllib.parse.urljoin(url, location)

        def part(offset):
            end = min(offset + self.part_size, total) - 1
            status, headers, data = request("GET", direct, headers={"Range": f"bytes={offset}-{end}"})  # no token
            assert status == 206, (status, data[:200])
            assert headers["content-range"] == f"bytes {offset}-{end}/{total}"
            return data

        with concurrent.futures.ThreadPoolExecutor(16) as pool:
            blob = b"".join(pool.map(part, range(0, total, self.part_size)))
        if sha(blob) != digest:
            raise OllamaError("digest mismatch, file must be downloaded again")
        return blob

    def pull(self, base, name):
        repo, tag = name.rsplit(":", 1)
        _, _, data = self.call("GET", f"{base}/v2/{repo}/manifests/{tag}")
        m = json.loads(data)
        if m["mediaType"] == MANIFEST_LIST:
            child = m["manifests"][0]["digest"]
            m = json.loads(self.download(base, repo, child))
        return [self.download(base, repo, layer["digest"]) for layer in [*m["layers"], m["config"]]]


class Upstream(http.server.ThreadingHTTPServer):
    """A registry like registry.ollama.ai: blobs are a redirect to a storage server."""

    daemon_threads = True

    def __init__(self):
        super().__init__(("127.0.0.1", 0), UpstreamHandler)
        self.manifests, self.blobs, self.fetched = {}, {}, []
        self.corrupt, self.fail, self.down = False, 0, False
        self.lock = threading.Lock()
        threading.Thread(target=self.serve_forever, daemon=True).start()
        self.url = f"http://127.0.0.1:{self.server_address[1]}"

    def add(self, name, layers, config=b"{}"):
        for b in [*layers, config]:
            self.blobs[sha(b)] = b
        self.manifests[name] = json.dumps({
            "mediaType": DOCKER_MANIFEST,
            "config": {"digest": sha(config), "size": len(config), "mediaType": "application/vnd.docker.container.image.v1+json"},
            "layers": [{"digest": sha(b), "size": len(b), "mediaType": "application/vnd.ollama.image.model"} for b in layers],
        }).encode()

    def handle_error(self, *_):
        pass


class UpstreamHandler(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *_):
        pass

    def answer(self, status, body=b"", **headers):
        self.send_response(status)
        for k, v in headers.items():
            self.send_header(k.replace("_", "-"), v)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        s = self.server
        if s.down:
            return self.answer(503)
        if m := re.fullmatch(r"/v2/library/([^/]+)/manifests/(.+)", self.path):
            data = s.manifests.get(f"{m[1]}:{m[2]}")
            return self.answer(200, data) if data else self.answer(404)
        if m := re.fullmatch(r"/v2/library/[^/]+/blobs/(.+)", self.path):
            return self.answer(307, Location=f"/storage/{m[1]}?signature=secret")
        if m := re.fullmatch(r"/storage/(sha256:\w+)\?signature=secret", self.path):
            data = s.blobs.get(m[1])
            if data is None:
                return self.answer(404)
            with s.lock:
                if s.fail > 0:
                    s.fail -= 1
                    return self.answer(500)
                s.fetched.append((m[1], self.headers.get("Range")))
            if s.corrupt:
                data = bytes(len(data))
            if r := re.fullmatch(r"bytes=(\d+)-(\d+)", self.headers.get("Range") or ""):
                a, b = int(r[1]), min(int(r[2]) + 1, len(data))
                return self.answer(206, data[a:b], Content_Range=f"bytes {a}-{b - 1}/{len(data)}")
            return self.answer(200, data)
        self.answer(404)


class Registry:
    def __init__(self, **env):
        self.data = tempfile.TemporaryDirectory()
        self.port, self.admin_port = free_port(), free_port()
        self.base = f"http://127.0.0.1:{self.port}"
        self.env = {
            "MK_LISTEN": f"127.0.0.1:{self.port}", "MK_ADMIN_LISTEN": f"127.0.0.1:{self.admin_port}",
            "MK_DATA": self.data.name, "MK_REGISTRY_TOKEN": ADMIN, "NO_PROXY": "*", "MK_LOG": os.environ.get("MK_LOG", "error"), **env,
        }
        self.start()

    def start(self):
        self.process = subprocess.Popen([BINARY], env=self.env)
        for _ in range(100):
            try:
                if request("GET", f"{self.base}/healthz")[0] == 200:
                    return
            except OSError:
                time.sleep(0.05)
        raise RuntimeError("the registry does not start")

    def stop(self, sig=signal.SIGTERM):
        self.process.send_signal(sig)
        self.process.wait(10)

    def close(self):
        self.stop()
        self.data.cleanup()

    def admin(self, method, path, body=None, token=ADMIN):
        data = json.dumps(body).encode() if body is not None else None
        headers = {"Authorization": f"Bearer {token}", "Content-Type": "application/json"}
        status, _, answer = request(method, f"http://127.0.0.1:{self.admin_port}{path}", data, headers)
        try:
            return status, json.loads(answer) if answer else None
        except ValueError:
            return status, answer.decode()

    def access(self, projects, clients):
        status, answer = self.admin("PUT", "/admin/v1/access", {"projects": projects, "clients": clients})
        assert status == 200, answer

    def blobs(self):
        return [f for _, _, files in os.walk(os.path.join(self.data.name, "blobs")) for f in files]


class RegistryTest(unittest.TestCase):
    def setUp(self):
        self.r = Registry()
        self.addCleanup(self.r.close)
        self.base = self.r.base
        self.writer, self.reader, self.stranger = OllamaClient(), OllamaClient(), OllamaClient()
        self.projects = [{"name": "team"}, {"name": "open", "public": True}, {"name": "secret"}]
        self.clients = [
            {"id": "1", "name": "gpu-1", "public_key": self.writer.public_key, "grants": {"team": "push", "open": "push"}},
            {"id": "2", "name": "gpu-2", "public_key": self.reader.public_key, "grants": {"team": "pull"}},
            {"id": "3", "name": "ci", "token_sha256": hashlib.sha256(b"s3cret").hexdigest(), "grants": {"team": "push", "secret": "push"}},
        ]
        self.r.access(self.projects, self.clients)

    def test_push_and_pull_like_ollama(self):
        weights, template = os.urandom(3_500_000), b"{{ .Prompt }}"
        config = json.dumps({"model_family": "llama", "model_type": "8B", "file_type": "Q4_K_M", "model_format": "gguf"}).encode()
        self.writer.push(self.base, "team/assistant:v1", [weights, template], config)
        self.assertEqual(self.reader.pull(self.base, "team/assistant:v1"), [weights, template, config])

        _, models = self.r.admin("GET", "/admin/v1/models")
        self.assertEqual(len(models), 1)
        tag = models[0]["tags"][0]
        self.assertEqual((tag["family"], tag["parameters"], tag["quantization"]), ("llama", "8B", "Q4_K_M"))
        self.assertEqual((tag["pushed_by"], tag["pulls"]), ("gpu-1", 1))
        self.assertEqual(tag["size"], tag["stored"])
        _, events = self.r.admin("GET", "/admin/v1/events")
        self.assertEqual([(e["action"], e["client"]) for e in events], [("pull", "gpu-2"), ("push", "gpu-1")])

    def test_a_second_version_only_uploads_what_is_new(self):
        shared = os.urandom(100_000)
        self.writer.push(self.base, "team/a:v1", [shared])
        self.assertEqual(self.writer.upload(self.base, "team/a", shared), "exists")
        self.assertEqual(self.writer.upload(self.base, "team/b", shared, mount_from="team/a"), "mounted")
        self.assertEqual(self.writer.upload(self.base, "team/c", shared, mount_from="secret/a"), "uploaded")

    def test_rights(self):
        self.writer.push(self.base, "team/a:v1", [b"x"])
        with self.assertRaisesRegex(OllamaError, "403.*may pull from project team, not push"):
            self.reader.push(self.base, "team/a:v2", [b"y"])
        with self.assertRaisesRegex(OllamaError, "403.*no access to project secret"):
            self.reader.pull(self.base, "secret/a:v1")
        # A public project needs no login to pull, but does to push.
        self.writer.push(self.base, "open/a:v1", [b"free"])
        self.assertEqual(self.stranger.pull(self.base, "open/a:v1")[0], b"free")
        self.assertIsNone(self.stranger.token)
        with self.assertRaisesRegex(OllamaError, "403.*not known yet"):
            self.stranger.push(self.base, "open/a:v2", [b"y"])

    def test_an_unknown_server_can_be_approved(self):
        with self.assertRaisesRegex(OllamaError, "approve key SHA256:"):
            self.stranger.pull(self.base, "team/a:v1")
        _, knocks = self.r.admin("GET", "/admin/v1/knocks")
        self.assertEqual([k["public_key"] for k in knocks], [self.stranger.public_key])
        self.r.access(self.projects, [*self.clients, {"id": "9", "name": "new", "public_key": self.stranger.public_key, "grants": {"team": "pull"}}])
        self.writer.push(self.base, "team/a:v1", [b"x"])
        self.assertEqual(self.stranger.pull(self.base, "team/a:v1")[0], b"x")
        self.assertEqual(self.r.admin("GET", "/admin/v1/knocks")[1], [])

    def test_removing_a_client_works_at_once(self):
        self.writer.push(self.base, "team/a:v1", [b"x"])
        self.reader.pull(self.base, "team/a:v1")
        self.r.access(self.projects, self.clients[:1])
        with self.assertRaises(OllamaError):
            self.reader.pull(self.base, "team/a:v1")

    def test_blob_links_open_one_file_of_one_model(self):
        self.writer.push(self.base, "team/a:v1", [b"weights", b"other"])
        url = f"{self.base}/v2/team/a/blobs/{sha(b'weights')}"
        self.assertEqual(request("GET", url)[0], 401)
        _, headers, _ = self.writer.call("GET", url)
        link = headers["location"]
        self.assertTrue(link.startswith("/v2/"), "relative, so it is right behind a TLS proxy")
        self.assertEqual(request("GET", self.base + link)[2], b"weights")
        self.assertEqual(request("GET", self.base + link.replace(sha(b"weights"), sha(b"other")))[0], 401)
        self.assertEqual(request("GET", self.base + link.replace("mk_sig=", "mk_sig=0"))[0], 401)

    def test_behind_a_tls_proxy_the_login_is_https(self):
        _, headers, _ = request("GET", f"{self.base}/v2/team/a/manifests/v1", headers={"Host": "models.example.net", "X-Forwarded-Proto": "https"})
        self.assertIn('realm="https://models.example.net/v2/token"', headers["www-authenticate"])

    def test_password_login_for_other_tools(self):
        basic = {"Authorization": "Basic " + base64.b64encode(b"ci:s3cret").decode()}
        status, _, body = request("GET", f"{self.base}/v2/token?service=x&scope=repository:team/a:pull", headers=basic)
        self.assertEqual(status, 200)
        bearer = {"Authorization": f"Bearer {json.loads(body)['token']}"}
        self.assertEqual(request("GET", f"{self.base}/v2/", headers=bearer)[0], 200)
        # One request with the whole file (skopeo, oras)
        blob = b"one go"
        self.assertEqual(request("POST", f"{self.base}/v2/team/a/blobs/uploads/?digest={sha(blob)}", blob, bearer)[0], 201)
        wrong = {"Authorization": "Basic " + base64.b64encode(b"ci:nope").decode()}
        self.assertEqual(request("GET", f"{self.base}/v2/token", headers=wrong)[0], 403)

    def test_what_does_not_fit_is_refused(self):
        self.writer.push(self.base, "team/a:v1", [b"x"])
        put = lambda ref, body: self.writer.call("PUT", f"{self.base}/v2/team/a/manifests/{ref}", body)
        missing = json.dumps({"layers": [{"digest": sha(b"never uploaded"), "size": 5}]}).encode()
        with self.assertRaisesRegex(OllamaError, "400.*was not uploaded"):
            put("v2", missing)
        with self.assertRaisesRegex(OllamaError, "400.*not a manifest"):
            put("v2", b"hello")
        with self.assertRaisesRegex(OllamaError, "400.*does not match"):
            put(sha(b"something else"), b'{"layers":[]}')
        _, headers, _ = self.writer.call("POST", f"{self.base}/v2/team/a/blobs/uploads/")
        with self.assertRaisesRegex(OllamaError, "400.*does not match the digest"):
            self.writer.call("PUT", f"{headers['location']}?digest={sha(b'a')}", b"b")
        for path in ["/v2/..%2f..%2fetc/a/manifests/v1", "/v2/team/..%2fa/manifests/v1", "/v2/team/a/blobs/sha256:..%2f..%2fsecret"]:
            status, _, _ = request("GET", self.base + path, headers={"Authorization": f"Bearer {self.writer.token}"})
            self.assertIn(status, (400, 404), path)

    def test_immutable_tags_and_quota(self):
        self.r.access([{"name": "team", "immutable_tags": True}, {"name": "open", "quota_bytes": 1000}], self.clients)
        self.writer.push(self.base, "team/a:v1", [b"x"])
        self.writer.push(self.base, "team/a:v1", [b"x"])  # the same again is fine
        with self.assertRaisesRegex(OllamaError, "403.*does not let tags change"):
            self.writer.push(self.base, "team/a:v1", [b"y"])
        with self.assertRaisesRegex(OllamaError, "403.*over its quota"):
            self.writer.push(self.base, "open/a:v1", [os.urandom(2000)])

    def test_delete_and_clean_up(self):
        shared = os.urandom(1000)
        self.writer.push(self.base, "team/a:v1", [shared, os.urandom(5000)])
        self.writer.push(self.base, "team/a:v2", [shared])
        before = len(self.r.blobs())
        self.assertEqual(self.r.admin("DELETE", "/admin/v1/models/team/a/v1")[0], 204)
        self.assertEqual(self.r.admin("POST", "/admin/v1/cleanup")[1]["blobs"], 0)  # grace period
        _, done = self.r.admin("POST", "/admin/v1/cleanup?grace=0")
        self.assertEqual(done["blobs"], 2)
        self.assertEqual(len(self.r.blobs()), before - 2)
        self.assertEqual(self.reader.pull(self.base, "team/a:v2")[0], shared)
        with self.assertRaises(FileNotFoundError):
            self.reader.pull(self.base, "team/a:v1")

    def test_copy_to_another_project(self):
        self.writer.push(self.base, "team/a:v1", [b"weights"])
        body = {"from": {"project": "team", "model": "a", "tag": "v1"}, "to": {"project": "open", "model": "b", "tag": "latest"}, "by": "jan"}
        self.assertEqual(self.r.admin("POST", "/admin/v1/copy", body)[0], 204)
        self.assertEqual(self.stranger.pull(self.base, "open/b:latest")[0], b"weights")

    def test_the_admin_api_needs_its_token(self):
        for path in ["/admin/v1/status", "/admin/v1/models"]:
            self.assertEqual(self.r.admin("GET", path, token="wrong")[0], 401)
        self.assertEqual(request("GET", f"{self.base}/admin/v1/status")[0], 404)  # not on the public port
        status, metrics = self.r.admin("GET", "/metrics", token="")
        self.assertEqual(status, 200)
        self.assertIn("modelkeeper_stored_bytes", metrics)

    def test_everything_survives_a_restart_without_the_panel(self):
        self.writer.push(self.base, "team/a:v1", [b"weights"])
        self.r.stop(signal.SIGKILL)
        self.r.start()
        self.assertEqual(self.reader.pull(self.base, "team/a:v1")[0], b"weights")


class CacheTest(unittest.TestCase):
    CHUNK = 4 * 1024 * 1024

    def setUp(self):
        self.up = Upstream()
        self.addCleanup(self.up.server_close)
        self.addCleanup(self.up.shutdown)
        self.r = Registry()
        self.addCleanup(self.r.close)
        self.configure(refresh_secs=3600)
        self.weights = os.urandom(3 * self.CHUNK + 12345)
        self.up.add("tiny:latest", [self.weights, b"template"])

    def configure(self, **settings):
        up = {"url": self.up.url, "namespace": "library"}
        self.r.access([{"name": "library", "public": True, "upstream": up, **settings}, {"name": "team", "public": True}], [])

    def cached(self, count):
        for _ in range(100):
            if len(self.r.blobs()) >= count:
                return
            time.sleep(0.05)
        self.fail(f"{len(self.r.blobs())} files in the store, expected {count}")

    def test_many_servers_pull_at_once_and_each_byte_is_fetched_once(self):
        with concurrent.futures.ThreadPoolExecutor(6) as pool:
            jobs = [pool.submit(OllamaClient().pull, self.r.base, "library/tiny:latest") for _ in range(6)]
            for j in jobs:
                self.assertEqual(j.result()[0], self.weights)
        self.cached(4)
        self.assertEqual(len(self.up.fetched), len(set(self.up.fetched)), "a chunk was fetched twice")
        self.assertEqual(len(self.up.fetched), 4 + 1 + 1)

        # From now on the upstream is not needed.
        self.up.down = True
        self.assertEqual(OllamaClient().pull(self.r.base, "library/tiny:latest")[0], self.weights)

    def test_a_new_version_is_picked_up_and_an_outage_is_not_noticed(self):
        self.configure(refresh_secs=0)
        client = OllamaClient()
        client.pull(self.r.base, "library/tiny:latest")
        self.up.add("tiny:latest", [b"version 2"])
        self.assertEqual(client.pull(self.r.base, "library/tiny:latest")[0], b"version 2")
        self.cached(5)
        self.up.down = True
        self.assertEqual(client.pull(self.r.base, "library/tiny:latest")[0], b"version 2")

    def test_errors_of_the_upstream(self):
        with self.assertRaises(FileNotFoundError):
            OllamaClient().pull(self.r.base, "library/missing:latest")
        self.up.fail = 2  # is retried
        self.assertEqual(OllamaClient().pull(self.r.base, "library/tiny:latest")[0], self.weights)

    def test_a_corrupt_file_is_not_kept(self):
        self.up.corrupt = True
        with self.assertRaisesRegex(OllamaError, "digest mismatch"):
            OllamaClient().pull(self.r.base, "library/tiny:latest")
        time.sleep(0.5)
        self.up.corrupt = False
        self.assertEqual(OllamaClient().pull(self.r.base, "library/tiny:latest")[0], self.weights)

    def test_a_broken_download_continues_after_a_restart(self):
        client = OllamaClient()
        client.call("GET", f"{self.r.base}/v2/library/tiny/manifests/latest")
        url = f"{self.r.base}/v2/library/tiny/blobs/{sha(self.weights)}"
        request("GET", url, headers={"Range": f"bytes=0-{2 * self.CHUNK - 1}"})
        before = len(self.up.fetched)
        self.assertEqual(before, 2)
        self.r.stop(signal.SIGKILL)
        self.r.start()
        self.assertEqual(client.pull(self.r.base, "library/tiny:latest")[0], self.weights)
        self.assertEqual(len([f for f in self.up.fetched if f[0] == sha(self.weights)]), 4)

    def test_only_files_named_by_a_manifest_are_fetched(self):
        self.up.blobs[sha(b"private")] = b"private"
        OllamaClient().pull(self.r.base, "library/tiny:latest")
        status, _, _ = request("GET", f"{self.r.base}/v2/library/tiny/blobs/{sha(b'private')}")
        self.assertEqual(status, 404)

    def test_a_manifest_list(self):
        child = self.up.manifests["tiny:latest"]
        self.up.blobs[sha(child)] = child
        self.up.manifests["multi:latest"] = json.dumps({
            "mediaType": MANIFEST_LIST, "manifests": [{"mediaType": DOCKER_MANIFEST, "digest": sha(child), "runner": "llama"}],
        }).encode()
        self.assertEqual(OllamaClient().pull(self.r.base, "library/multi:latest")[0], self.weights)
        self.cached(5)
        self.assertEqual(self.r.admin("POST", "/admin/v1/cleanup?grace=0")[1]["blobs"], 0)

    def test_a_cached_model_can_be_kept_in_a_project(self):
        body = {"from": {"project": "library", "model": "tiny", "tag": "latest"}, "to": {"project": "team", "model": "tiny", "tag": "v1"}}
        OllamaClient().call("GET", f"{self.r.base}/v2/library/tiny/manifests/latest")
        status, answer = self.r.admin("POST", "/admin/v1/copy", body)
        self.assertEqual((status, "pull it once first" in answer["error"]), (422, True))
        OllamaClient().pull(self.r.base, "library/tiny:latest")
        self.cached(4)
        time.sleep(0.2)
        self.assertEqual(self.r.admin("POST", "/admin/v1/copy", body)[0], 204)
        self.r.admin("DELETE", "/admin/v1/models/library/tiny")
        self.r.admin("POST", "/admin/v1/cleanup?grace=0")
        self.assertEqual(OllamaClient().pull(self.r.base, "team/tiny:v1")[0], self.weights)


class FakeOllama(http.server.BaseHTTPRequestHandler):
    """The API of an Ollama server, for the jobs."""

    calls = []

    def log_message(self, *_):
        pass

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        self.calls.append((self.path, body))
        self.send_response(200)
        self.end_headers()
        if self.path == "/api/copy":
            return
        lines = [{"status": "pulling manifest"}, {"status": "pulling x", "digest": "sha256:x", "total": 100, "completed": 40}]
        if "slow" in body["model"]:
            self.wfile.write(b"".join(json.dumps(x).encode() + b"\n" for x in lines))
            self.wfile.flush()
            time.sleep(5)
        lines.append({"error": "pull model manifest: file does not exist"} if "bad" in body["model"] else {"status": "success"})
        self.wfile.write(b"".join(json.dumps(x).encode() + b"\n" for x in lines))


class JobTest(unittest.TestCase):
    def setUp(self):
        self.r = Registry()
        self.addCleanup(self.r.close)
        server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), FakeOllama)
        server.daemon_threads = True
        threading.Thread(target=server.serve_forever, daemon=True).start()
        self.addCleanup(server.server_close)
        self.addCleanup(server.shutdown)
        self.server = f"http://127.0.0.1:{server.server_address[1]}"
        FakeOllama.calls.clear()

    def run_job(self, **job):
        status, answer = self.r.admin("POST", "/admin/v1/jobs", {"server": self.server, **job})
        self.assertEqual(status, 202, answer)
        for _ in range(100):
            _, job = self.r.admin("GET", f"/admin/v1/jobs/{answer['id']}")
            if job["state"] != "running":
                return job
            time.sleep(0.05)
        self.fail("the job does not end")

    def test_jobs(self):
        job = self.run_job(kind="pull", model="models.lan/team/a:v1", insecure=True)
        self.assertEqual((job["state"], job["completed"], job["total"]), ("done", 100, 100))
        self.assertEqual(FakeOllama.calls, [("/api/pull", {"model": "models.lan/team/a:v1", "insecure": True, "stream": True})])
        job = self.run_job(kind="pull", model="models.lan/team/bad:v1")
        self.assertEqual((job["state"], job["status"]), ("failed", "pull model manifest: file does not exist"))
        FakeOllama.calls.clear()
        self.assertEqual(self.run_job(kind="push", model="models.lan/team/a:v1", source="a")["state"], "done")
        self.assertEqual([c[0] for c in FakeOllama.calls], ["/api/copy", "/api/push"])

    def test_cancel_and_no_double_work(self):
        job = {"kind": "pull", "server": self.server, "model": "models.lan/team/slow:v1"}
        _, first = self.r.admin("POST", "/admin/v1/jobs", job)
        self.assertEqual(self.r.admin("POST", "/admin/v1/jobs", job)[0], 422)
        time.sleep(0.3)
        self.assertEqual(self.r.admin("GET", f"/admin/v1/jobs/{first['id']}")[1]["completed"], 40)
        self.assertEqual(self.r.admin("DELETE", f"/admin/v1/jobs/{first['id']}")[0], 204)
        self.assertEqual(self.r.admin("GET", f"/admin/v1/jobs/{first['id']}")[1]["state"], "cancelled")


if __name__ == "__main__":
    unittest.main()
