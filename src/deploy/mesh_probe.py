"""One persistent mesh endpoint. Only the controller pipe can initiate requests."""
import http.client
import http.server
import json
import signal
import sys
import threading
import uuid


class Handler(http.server.BaseHTTPRequestHandler):
    timeout = 5

    def do_GET(self):
        body = json.dumps({"service": name, "task": instance, "trace": self.headers.get("X-Lab-Trace"),
                           "dependencies": {}, "tls": False}).encode()
        self.send_response(200)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *args):
        pass


def probe(peer, port):
    challenge = uuid.uuid4().hex
    conn = http.client.HTTPConnection(address, port, timeout=12)
    try:
        conn.request("GET", "/health", headers={"X-Lab-Trace": challenge})
        response = conn.getresponse()
        reply = json.load(response)
        if response.status != 200 or reply["service"] != peer or reply["trace"] != challenge:
            raise RuntimeError(f"unexpected reply from {reply} on {port}")
        return reply["task"]
    finally:
        conn.close()


def egress(sink, token, blocked):
    conn = http.client.HTTPConnection(sink, 18080, timeout=4 if blocked else 10)
    try:
        try:
            conn.request("GET", "/")
            response = conn.getresponse()
        except (TimeoutError, ConnectionResetError, ConnectionRefusedError, http.client.RemoteDisconnected):
            if blocked:
                return
            raise
        if blocked or response.status != 200 or response.read() != token.encode():
            raise RuntimeError("unexpected egress response")
    finally:
        conn.close()


if __name__ == "__main__":
    signal.alarm(180)
    name, instance, port, address = sys.argv[1:]
    if int(port):
        listener = http.server.ThreadingHTTPServer(("0.0.0.0", int(port)), Handler)
        threading.Thread(target=listener.serve_forever, daemon=True).start()
    print("ready", flush=True)
    peers, sink, token, blocked = json.loads(sys.stdin.readline())
    results = {}
    for peer, target in peers.items():
        try:
            results[peer] = probe(peer, target)
        except Exception as error:
            raise RuntimeError(f"{name}/{instance} -> {peer}:{target} failed") from error
    print(json.dumps(results), flush=True)
    if sys.stdin.readline():
        try:
            egress(sink, token, blocked)
            print("ok", flush=True)
        except Exception as error:
            print(f"{type(error).__name__} {error}", flush=True)
