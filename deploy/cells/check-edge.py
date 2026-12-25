#!/usr/bin/env python3
"""Exercise the real Caddy header/path bridge using a disposable HTTPS fixture."""
import argparse
from concurrent.futures import ThreadPoolExecutor
import hashlib
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import shutil
import socket
import ssl
import subprocess
import tempfile
import threading
import time
import urllib.error
import urllib.request


class Echo(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    lock = threading.Lock()
    busy, most = {}, {}

    def do_GET(self):
        self.respond()

    def do_POST(self):
        self.respond()

    def respond(self):
        body = self.rfile.read(int(self.headers.get("Content-Length", "0")))
        kind = self.path.rsplit("/", 1)[-1]
        with self.lock:
            self.busy[kind] = self.busy.get(kind, 0) + 1
            self.most[kind] = max(self.most.get(kind, 0), self.busy[kind])
        if kind in ("mcp", "poll", "me"):
            time.sleep(0.2)
        with self.lock:
            self.busy[kind] -= 1
        result = json.dumps({"path": self.path,
                             "headers": {k.lower(): v for k, v in self.headers.items()},
                             "body_sha256": hashlib.sha256(body).hexdigest()}).encode()
        self.send_response(401 if kind.startswith("refused") else 200)
        if kind == "refused-by-service":
            self.send_header("X-Frame-Options", "DENY")
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(result)))
        self.end_headers()
        self.wfile.write(result)

    def log_message(self, *args):
        pass


def free_port():
    with socket.socket() as listener:
        listener.bind(("127.0.0.1", 0))
        return listener.getsockname()[1]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--caddy", default=shutil.which("caddy"))
    args = parser.parse_args()
    if not args.caddy:
        parser.error("Pass --caddy /absolute/path/to/caddy")
    template = Path(__file__).with_name("Caddyfile.example").read_text()
    env = dict(os.environ, CELLS_CONNECT_HOST="fixture.silicon-connect.test",
               CELLS_CONNECT_PUBLISHABLE_KEY="fixture-publishable-key")
    with tempfile.TemporaryDirectory(prefix="silicon-connect-edge-") as directory:
        root = Path(directory)
        cert, key = root/"cert.pem", root/"key.pem"
        subprocess.run(["openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes",
                        "-keyout", str(key), "-out", str(cert), "-days", "1",
                        "-subj", "/CN=origin.silicon-connect.test",
                        "-addext", "subjectAltName=DNS:origin.silicon-connect.test"],
                       check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        ThreadingHTTPServer.request_queue_size = 128
        upstream = ThreadingHTTPServer(("127.0.0.1", 0), Echo)
        tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        tls.load_cert_chain(cert, key)
        upstream.socket = tls.wrap_socket(upstream.socket, server_side=True)
        thread = threading.Thread(target=upstream.serve_forever, daemon=True)
        thread.start()
        port = free_port()
        config = template.replace("api.connect.teamofsilicons.com {", f"http://127.0.0.1:{port} {{")
        config = config.replace("reverse_proxy https://api.cells.teamofsilicons.com",
                                f"reverse_proxy https://127.0.0.1:{upstream.server_port}")
        config = config.replace("tls_server_name api.cells.teamofsilicons.com",
                                "tls_server_name origin.silicon-connect.test\n"+
                                "\t\t\ttls_trust_pool file "+str(cert))
        path = root/"Caddyfile"
        path.write_text("{\n\tadmin off\n}\n"+config)
        # Only the test uses a private trust root. The production template keeps
        # ordinary verified public TLS and contains no insecure-skip option.
        with (root/"caddy.log").open("wb") as log:
            process = subprocess.Popen([args.caddy, "run", "--config", str(path),
                                        "--adapter", "caddyfile"], env=env,
                                       stdout=log, stderr=subprocess.STDOUT)
            try:
                deadline = time.monotonic()+10
                while True:
                    try:
                        with socket.create_connection(("127.0.0.1", port), timeout=0.2):
                            break
                    except OSError:
                        if process.poll() is not None or time.monotonic() > deadline:
                            raise RuntimeError("Caddy fixture startup failed")
                        time.sleep(0.05)
                body = b'{"event":"signed_out","bytes":"\\u0000"}\n'
                headers = {"Authorization": "Bearer genuine-fixture-bearer",
                           "X-Connect-Authorization": "Bearer forged-fixture-bearer",
                           "apikey": "forged-cell-key", "X-Cells-Identity": "forged-context",
                           "X-Cells-Cdn-Proof": "forged-proof",
                           "X-Forwarded-Host": "attacker.invalid",
                           "X-Forwarded-For": "192.0.2.123",
                           "Forwarded": "host=attacker.invalid",
                           "Content-Type": "application/json"}
                request = urllib.request.Request(f"http://127.0.0.1:{port}/webhooks/accounts?x=one%20two",
                                                 data=body, headers=headers)
                with urllib.request.urlopen(request, timeout=5) as response:
                    result = json.load(response)
                received = result["headers"]
                assert result["path"] == "/services/silicon-connect/webhooks/accounts?x=one%20two"
                assert result["body_sha256"] == hashlib.sha256(body).hexdigest()
                assert received.get("x-connect-authorization") == "Bearer genuine-fixture-bearer"
                assert "authorization" not in received
                assert not any(k.startswith("x-cells-") for k in received)
                assert not any(k.startswith("x-forwarded-") for k in received)
                assert "forwarded" not in received
                assert received["apikey"] == "fixture-publishable-key"
                assert received["host"] == "fixture.silicon-connect.test"
                request = urllib.request.Request(f"http://127.0.0.1:{port}/health",
                                                 headers={"X-Connect-Authorization": "Bearer forged"})
                with urllib.request.urlopen(request, timeout=5) as response:
                    result = json.load(response)
                assert result["headers"].get("x-connect-authorization", "") == ""
                assert result["path"] == "/services/silicon-connect/health"
                def refused(by):
                    try:
                        urllib.request.urlopen(f"http://127.0.0.1:{port}/refused-by-{by}", timeout=5)
                    except urllib.error.HTTPError as error:
                        return error.code, json.load(error)
                assert refused("service")[0] == 401
                status, answer = refused("cells")
                assert status == 503 and answer["error"]["code"] == "service_restarting"

                def call(suffix):
                    data = None if suffix == "me" else b"{}"
                    with urllib.request.urlopen(urllib.request.Request(
                            f"http://127.0.0.1:{port}/api/v1/{suffix}", data=data), timeout=20) as response:
                        return response.status
                with ThreadPoolExecutor(75) as pool:
                    answers = list(pool.map(call, ["connections/a/mcp", "hosts/a/poll", "me"] * 25))
                assert answers == [200] * 75
                assert Echo.most["mcp"] == 7 and Echo.most["me"] == 2 and Echo.most["poll"] > 7, Echo.most
                print(json.dumps({"passed": True, "checks": ["verified upstream TLS", "bearer transport",
                    "spoofed bearer replacement", "missing bearer remains unauthenticated", "cell header removal",
                    "publishable key replacement", "cell Host distinct from verified TLS origin",
                    "forwarded header removal", "path and query preservation",
                    "webhook body preservation",
                    "parallel requests wait at the edge",
                    "a Cells refusal is not a sign-out"]}))
            except Exception:
                print((root/"caddy.log").read_text()[-3000:])
                raise
            finally:
                process.terminate()
                try:
                    process.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    process.kill()
                    process.wait()
                upstream.shutdown()
                upstream.server_close()


if __name__ == "__main__":
    main()
