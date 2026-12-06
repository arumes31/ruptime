"""HTTP server that requires NTLM, verified independently by pyspnego's NTLM acceptor (MS-NLMP).

Accepts user "user" in domain "DOM" with password "secret". Used by the ignored `ntlm_against_pyspnego` test in
src/http.rs; run it with:
  docker run --rm -d --name ruptime-test-ntlm -p 58080:8080 -v <repo>/crates/monitors-net/tests:/t \
    python:3.12-slim sh -c "pip install -q pyspnego && python /t/ntlm_server.py"
"""
import base64
import os
import tempfile
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

import spnego

users = tempfile.NamedTemporaryFile("w", delete=False)
users.write("DOM:user:secret\n")
users.close()
os.environ["NTLM_USER_FILE"] = users.name


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"  # NTLM is bound to the connection

    def reply(self, code, body=b"", challenge=None):
        self.send_response(code)
        self.send_header("WWW-Authenticate", "NTLM" + (" " + challenge if challenge else ""))
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        auth = self.headers.get("Authorization", "")
        if not auth.startswith("NTLM "):
            return self.reply(401)
        token = base64.b64decode(auth[5:])
        if token[8:12] == b"\x01\x00\x00\x00":
            self.ctx = spnego.server(protocol="ntlm")
        ctx = getattr(self, "ctx", None)
        if ctx is None:
            return self.reply(401)
        try:
            out = ctx.step(token)
        except Exception as e:  # wrong password or malformed message
            self.log_message("NTLM rejected: %s", e)
            self.ctx = None
            return self.reply(401)
        if ctx.complete:
            body = ("welcome " + ctx.client_principal).encode()
            self.send_response(200)
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)
        else:
            self.reply(401, challenge=base64.b64encode(out).decode())


ThreadingHTTPServer(("0.0.0.0", 8080), Handler).serve_forever()
