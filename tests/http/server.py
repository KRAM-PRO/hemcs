"""A distinct identity for each real ECS task. No routing logic lives here."""

import json
import os
import secrets
import signal
import sys
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

identity = {
    "service": os.environ["PROBE_SERVICE"],
    "version": os.getenv("PROBE_VERSION", "blue"),
    "instance": secrets.token_hex(12),
}


class Probe(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, fmt, *args):
        pass

    def do_GET(self):
        length = int(self.headers.get("Content-Length", "0"))
        if length < 0 or length > 4096:
            self.send_error(413)
            return
        response = dict(
            identity,
            method=self.command,
            path=self.path,
            body=self.rfile.read(length).decode(),
            probe=self.headers.get("X-Kramecs-Probe"),
        )
        payload = json.dumps(response)
        print(payload)
        self.send_response(503 if self.path.endswith("/error") else 200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(payload)))
        self.end_headers()
        self.wfile.write(payload.encode())

    do_POST = do_GET


with ThreadingHTTPServer(("0.0.0.0", 80), Probe) as httpd:
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(0))
    print(json.dumps(dict(identity, ready=True)))
    httpd.serve_forever()
