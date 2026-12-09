"""HTTPS fixture mounted into each development Swarm task."""
import concurrent.futures
import http.server
import json
import os
import socket
import ssl
import socketserver
import threading
import urllib.error
import urllib.request

SERVICE = os.environ["SERVICE"]
TASK_ID = os.environ["TASK_ID"]
DEPS = json.loads(os.environ["DEPENDENCIES"])
PEERS = json.loads(os.environ["PEERS"])
CA = "/run/configs/mesh-ca.pem"
client = ssl.create_default_context(cafile=CA)


def dependency(peer, port, trace, fault, path):
    try:
        request = urllib.request.Request(f"https://{peer}:{port}/{path}", headers={"X-Lab-Trace": trace, "X-Lab-Fault": fault})
        with urllib.request.urlopen(request, context=client, timeout=35) as response:
            body = json.load(response)
            if body["service"] != peer or body["trace"] != trace:
                raise ValueError("unexpected response identity or trace")
            return {"status": response.status, "result": body}
    except urllib.error.HTTPError as error:
        return {"status": error.code, "result": json.load(error)}
    except Exception as error:
        return {"status": 502, "error": str(error)}


def response(path, trace, fault):
    children = {}
    targets = {"/peers": PEERS, "/chain": DEPS}.get(path, {})
    if targets:
        child_path = "health" if path == "/peers" else "chain"
        with concurrent.futures.ThreadPoolExecutor(max_workers=len(targets)) as pool:
            futures = {peer: pool.submit(dependency, peer, port, trace, fault, child_path) for peer, port in targets.items()}
            children = {peer: task.result() for peer, task in futures.items()}
    status = 200 if all(c["status"] == 200 for c in children.values()) else 502
    if fault == "audit" and SERVICE.startswith("audit.") and path == "/chain":
        status = 503
    return status, {"service": SERVICE, "task": TASK_ID, "trace": trace, "dependencies": children}


def wire_reply(packet):
    req = json.loads(packet)
    if req["path"] not in ("/health", "/peers", "/chain"):
        raise ValueError("unknown mesh request")
    return json.dumps(response(req["path"], req["trace"], req.get("fault", ""))).encode()


class Datagram(socketserver.BaseRequestHandler):
    def handle(self):
        packet, sock = self.request
        sock.sendto(wire_reply(packet), self.client_address)


class Service(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    wbufsize = 65536

    def do_GET(self):
        if self.path == "/hold":
            self.send_response(200)
            self.send_header("Content-Length", "65537")
            self.end_headers()
            self.wfile.write(b"x" * 65536)
            self.wfile.flush()
            self.connection.settimeout(120)
            self.connection.recv(1)
            self.close_connection = True
            return
        if self.path not in ("/health", "/peers", "/chain"):
            self.send_error(404)
            return
        status, body = response(self.path, self.headers.get("X-Lab-Trace", ""), self.headers.get("X-Lab-Fault", ""))
        body["tls"] = isinstance(self.connection, ssl.SSLSocket)
        data = json.dumps(body).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)


class MeshServer(http.server.ThreadingHTTPServer):
    request_queue_size = socket.SOMAXCONN

    def finish_request(self, request, address):
        # Runs in the request worker. TLS clients and the proxy's HTTP upstream share the fixture.
        first = request.recv(1, socket.MSG_PEEK)
        if first == b"{" and os.environ.get("INGRESS_PROTOCOL") == "tcp":
            with request.makefile("rb") as stream:
                request.sendall(wire_reply(stream.readline(65536)) + b"\n")
        elif first == b"\x16":
            with self.tls.wrap_socket(request, server_side=True) as tls:
                super().finish_request(tls, address)
        else:
            super().finish_request(request, address)


def https_server(address, cert, key):
    server = MeshServer(address, Service)
    tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    tls.load_cert_chain(cert, key)
    server.tls = tls
    return server


if __name__ == "__main__":
    addr = ("0.0.0.0", int(os.environ["PORT"]))
    if os.environ.get("INGRESS_PROTOCOL") == "udp":
        udp = socketserver.ThreadingUDPServer(addr, Datagram)
        threading.Thread(target=udp.serve_forever, daemon=True).start()
    with https_server(addr, "/run/secrets/tls.crt", "/run/secrets/tls.key") as server:
        server.serve_forever()
