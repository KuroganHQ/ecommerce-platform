import hashlib
import hmac
import json
import os
import re
import time
from http.server import BaseHTTPRequestHandler, HTTPServer

SECRET = os.environ["WEBHOOK_SECRET"].encode()
MAX_AGE_SECONDS = 300


def is_genuine(header: str, raw_body: bytes) -> bool:
    parts = re.fullmatch(r"t=([0-9]+),v1=([0-9a-f]{64})", header)
    if not parts:
        return False
    sent_at, signature = parts.groups()
    if abs(time.time() - int(sent_at)) > MAX_AGE_SECONDS:
        return False
    expected = hmac.new(SECRET, sent_at.encode() + b"." + raw_body, hashlib.sha256).hexdigest()
    return hmac.compare_digest(expected, signature)


class Receiver(BaseHTTPRequestHandler):
    def do_POST(self):
        raw_body = self.rfile.read(int(self.headers.get("Content-Length", 0)))
        if not is_genuine(self.headers.get("X-Signature", ""), raw_body):
            self.send_response(401)
        else:
            event = json.loads(raw_body)
            print(self.headers["X-Webhook-Id"], event["type"], event["data"], flush=True)
            self.send_response(204)
        self.end_headers()


HTTPServer(("", int(os.environ.get("PORT", "4000"))), Receiver).serve_forever()
