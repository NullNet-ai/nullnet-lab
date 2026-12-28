"""One persistent mesh endpoint. Only the controller pipe can initiate requests."""
from concurrent.futures import ThreadPoolExecutor
from contextlib import ExitStack
import http.client
import http.server
import json
import select
import signal
import socket
import sys
import threading
import time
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


IP_PKTINFO = 8  # Linux


def udp_listener(sock, service, task, token, leaks):
    prefix = (token + ":").encode()
    sock.setsockopt(socket.IPPROTO_IP, IP_PKTINFO, 1)
    while True:
        packet, control, _, client = sock.recvmsg(1024, 128)
        if not packet.startswith(prefix):
            continue
        if packet.startswith(prefix + b"deny:"):
            leaks.set()
        # Reply from the address the datagram reached, including on multihomed tasks.
        info = next(data for level, kind, data in control if level == socket.IPPROTO_IP and kind == IP_PKTINFO)
        source = bytes(4) + info[8:12] + bytes(4)
        reply = packet + b":" + service.encode() + b":" + task.encode()
        sock.sendmsg([reply], [(socket.IPPROTO_IP, IP_PKTINFO, source)], 0, client)


def udp_send(sock, target, payload, connected):
    if connected:
        sock.connect(target)
        sock.send(payload)
    else:
        sock.sendto(payload, target)


def udp_probe(host, port, identity):
    # A single datagram per fresh socket. TCP retry must not hide a lost first packet.
    for connected in (False, True):
        trace = f"{identity}:{uuid.uuid4().hex}".encode()
        with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as sock:
            sock.settimeout(12)
            try:
                udp_send(sock, (host, port), trace, connected)
                reply, source = sock.recvfrom(1024)
            except OSError as error:
                mode = "connected" if connected else "sendto"
                raise RuntimeError(f"UDP {mode} to {host}:{port}: {error}") from error
        if source != (host, port) or not reply.startswith(trace + b":"):
            raise RuntimeError(f"Unexpected UDP response from {source} for {identity}")
        yield reply[len(trace) + 1:].decode()


def probe(peer, port, address, token):
    tasks = set(udp_probe(address, port, token))
    challenge = uuid.uuid4().hex
    conn = http.client.HTTPConnection(address, port, timeout=12)
    try:
        conn.request("GET", "/health", headers={"X-Lab-Trace": challenge})
        response = conn.getresponse()
        reply = json.load(response)
        if response.status != 200 or reply["service"] != peer or reply["trace"] != challenge:
            raise RuntimeError(f"unexpected reply from {reply} on {port}")
        task = reply["task"]
        if tasks != {f"{peer}:{task}"}:
            raise RuntimeError(f"UDP backend {tasks} disagrees with TCP {peer}:{task}")
        return task
    finally:
        conn.close()


def egress(sink, token, blocked):
    if blocked:
        deny(sink, 18080, token)
        return
    for interface in udp_probe(sink, 18080, token):
        if not interface:
            raise RuntimeError("Missing UDP responder interface")
    conn = http.client.HTTPConnection(sink, 18080, timeout=10)
    try:
        conn.request("GET", "/")
        response = conn.getresponse()
        if response.status != 200 or response.read() != token.encode():
            raise RuntimeError("unexpected egress response")
    finally:
        conn.close()


def deny(host, port, token):
    target = host, port
    with ExitStack() as stack:
        sockets = []
        for connected in (False, True):
            sock = stack.enter_context(socket.socket(socket.AF_INET, socket.SOCK_DGRAM))
            udp_send(sock, target, f"{token}:deny:{uuid.uuid4().hex}".encode(), connected)
            sockets.append(sock)
        deadline = time.monotonic() + 4
        try:
            with socket.create_connection(target, timeout=4):
                raise RuntimeError(f"Forbidden TCP connection reached {host}:{port}")
        except (TimeoutError, ConnectionResetError, ConnectionRefusedError):
            pass
        while sockets:
            ready, _, _ = select.select(sockets, [], [], max(0, deadline - time.monotonic()))
            if not ready:
                break
            for sock in ready:
                try:
                    sock.recv(1024)
                except ConnectionRefusedError:
                    sockets.remove(sock)
                else:
                    raise RuntimeError(f"Forbidden UDP reply from {host}:{port}")


def isolation(peers, sink, token, blocked):
    # Use the same IP and ports for the allowed and denied probes.
    def check(item):
        peer, port = item
        try:
            if blocked:
                deny(sink, port, token)
            else:
                probe(peer, port, sink, token)
        except Exception as error:
            raise RuntimeError(f"{peer}: {error}") from error

    with ThreadPoolExecutor(len(peers)) as pool:
        list(pool.map(check, peers.items()))
    egress(sink, token, blocked)


if __name__ == "__main__":
    signal.alarm(360)
    name, instance, port, address, token = sys.argv[1:]
    leaks = threading.Event()
    if int(port):
        udp = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        udp.bind(("0.0.0.0", int(port)))
        threading.Thread(target=udp_listener, args=(udp, name, instance, token, leaks), daemon=True).start()
        listener = http.server.ThreadingHTTPServer(("0.0.0.0", int(port)), Handler)
        threading.Thread(target=listener.serve_forever, daemon=True).start()
    print("ready", flush=True)
    peers, sink, blocked = json.loads(sys.stdin.readline())
    results = {}
    for peer, target in peers.items():
        try:
            results[peer] = probe(peer, target, address, token)
        except Exception as error:
            raise RuntimeError(f"{name}/{instance} -> {peer}:{target} failed: {error}") from error
    print(json.dumps(results), flush=True)
    for command in sys.stdin:
        try:
            if command.strip() == "finish":
                if leaks.is_set():
                    raise RuntimeError(f"Forbidden UDP packet reached {name}/{instance}")
            elif command.strip() == "egress":
                egress(sink, token, blocked)
            else:
                isolation(peers, sink, token, json.loads(command))
            print("ok", flush=True)
        except Exception as error:
            print(f"{type(error).__name__} {error}", flush=True)
