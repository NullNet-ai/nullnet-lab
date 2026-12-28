"""One persistent mesh endpoint. Only the controller pipe can initiate requests."""
from concurrent.futures import ThreadPoolExecutor
import http.client
import http.server
import json
import signal
import socket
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


def probe(peer, port, address):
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
    if blocked:
        deny(sink, 18080)
        return
    conn = http.client.HTTPConnection(sink, 18080, timeout=10)
    try:
        conn.request("GET", "/")
        response = conn.getresponse()
        if response.status != 200 or response.read() != token.encode():
            raise RuntimeError("unexpected egress response")
    finally:
        conn.close()


def deny(host, port):
    try:
        with socket.create_connection((host, port), timeout=4):
            raise RuntimeError(f"Forbidden connection reached {host}:{port}")
    except (TimeoutError, ConnectionResetError, ConnectionRefusedError):
        return


def isolation(peers, sink, token, blocked):
    # Use the same IP and ports for the allowed and denied probes.
    def check(item):
        peer, port = item
        try:
            if blocked:
                deny(sink, port)
            else:
                probe(peer, port, sink)
        except Exception as error:
            raise RuntimeError(f"{peer}: {error}") from error

    with ThreadPoolExecutor(len(peers)) as pool:
        list(pool.map(check, peers.items()))
    egress(sink, token, blocked)


if __name__ == "__main__":
    signal.alarm(360)
    name, instance, port, address = sys.argv[1:]
    if int(port):
        listener = http.server.ThreadingHTTPServer(("0.0.0.0", int(port)), Handler)
        threading.Thread(target=listener.serve_forever, daemon=True).start()
    print("ready", flush=True)
    peers, sink, token, blocked = json.loads(sys.stdin.readline())
    results = {}
    for peer, target in peers.items():
        try:
            results[peer] = probe(peer, target, address)
        except Exception as error:
            raise RuntimeError(f"{name}/{instance} -> {peer}:{target} failed") from error
    print(json.dumps(results), flush=True)
    for command in sys.stdin:
        try:
            if command.strip() == "egress":
                egress(sink, token, blocked)
            else:
                isolation(peers, sink, token, json.loads(command))
            print("ok", flush=True)
        except Exception as error:
            print(f"{type(error).__name__} {error}", flush=True)
