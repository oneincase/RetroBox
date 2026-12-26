#!/usr/bin/env python3
"""Exercise two test clients against a private, disposable loopback DAV server."""
import http.server
import os
from pathlib import Path
import ssl
import subprocess
import tempfile
import threading

REPO = Path(__file__).resolve().parents[2]


class Dav(http.server.BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def reply(self, code, body=b"", tag=None):
        self.send_response(code)
        self.send_header("Content-Length", str(len(body)))
        if tag:
            self.send_header("ETag", tag)
        self.end_headers()
        self.wfile.write(body)

    def do_PROPFIND(self):
        self.rfile.read(int(self.headers.get("Content-Length", 0)))
        if self.path != "/dav/" or self.headers.get("Depth") != "1":
            return self.reply(400)
        entries = "".join(
            f"<D:response><D:href>{path}</D:href><D:propstat>"
            "<D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response>"
            for path in ["/dav/", *self.server.objects]
        )
        self.reply(207, f'<D:multistatus xmlns:D="DAV:">{entries}</D:multistatus>'.encode())

    def do_GET(self):
        if self.path not in self.server.objects:
            return self.reply(404)
        data, tag = self.server.objects[self.path]
        self.reply(200, data, tag)

    def do_PUT(self):
        data = self.rfile.read(int(self.headers["Content-Length"]))
        exists = self.path in self.server.objects
        if exists:
            if self.headers.get("If-Match") != self.server.objects[self.path][1]:
                return self.reply(412)
        elif self.headers.get("If-None-Match") != "*":
            return self.reply(412)
        self.server.writes += 1
        self.server.objects[self.path] = data, f'"rev-{self.server.writes}"'
        if self.server.drop_next:
            self.server.drop_next = False
            self.close_connection = True  # write committed, response lost
            return
        self.reply(204 if exists else 201)


def certificates(root):
    def openssl(*args):
        subprocess.run(["openssl", *args], cwd=root, check=True, capture_output=True)

    openssl("req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "1",
            "-keyout", "ca.key", "-out", "ca.pem", "-subj", "/CN=RetroBox test CA",
            "-addext", "basicConstraints=critical,CA:TRUE")
    openssl("req", "-newkey", "rsa:2048", "-nodes", "-keyout", "server.key",
            "-out", "server.csr", "-subj", "/CN=127.0.0.1")
    (root / "extensions").write_text(
        "subjectAltName=IP:127.0.0.1\nbasicConstraints=CA:FALSE\nextendedKeyUsage=serverAuth\n"
    )
    openssl("x509", "-req", "-days", "1", "-in", "server.csr", "-CA", "ca.pem",
            "-CAkey", "ca.key", "-CAcreateserial", "-extfile", "extensions", "-out", "server.pem")
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    context.load_cert_chain(root / "server.pem", root / "server.key")
    return context


def run(root):
    with http.server.HTTPServer(("127.0.0.1", 0), Dav) as server:
        server.socket = certificates(root).wrap_socket(server.socket, server_side=True)
        server.objects = {}
        server.writes = 0
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            for phase, expected_writes in [("seed", 3), ("interrupt", 4), ("resume", 5)]:
                server.drop_next = phase == "interrupt"
                env = dict(os.environ, RETROBOX_TEST_DAV_ROOT=str(root),
                           RETROBOX_TEST_DAV_PORT=str(server.server_port),
                           RETROBOX_TEST_DAV_PHASE=phase)
                subprocess.run(
                    ["cargo", "test", "--locked", "-p", "retrobox-sync", "--lib",
                     "https_rotation_restart", "--", "--ignored"],
                    env=env, cwd=REPO, check=True, timeout=300,
                )
                if server.writes != expected_writes or len(server.objects) != 2:
                    raise RuntimeError(f"unexpected remote writes after {phase}")
                print(f"PASS {phase} ({server.writes} cumulative writes)", flush=True)
        finally:
            server.shutdown()
            thread.join()


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="retrobox-dav-") as temp:
        run(Path(temp))
