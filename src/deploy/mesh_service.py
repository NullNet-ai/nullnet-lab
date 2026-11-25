"""HTTPS fixture mounted into each development Swarm task."""
import concurrent.futures
import http.server
import json
import os
import ssl
import urllib.error
import urllib.request

SERVICE = os.environ["SERVICE"]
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


class Service(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        if self.path not in ("/health", "/peers", "/chain"):
            self.send_error(404)
            return
        trace = self.headers.get("X-Lab-Trace", "")
        fault = self.headers.get("X-Lab-Fault", "")
        children = {}
        targets = {"/peers": PEERS, "/chain": DEPS}.get(self.path, {})
        if targets:
            path = "health" if self.path == "/peers" else "chain"
            with concurrent.futures.ThreadPoolExecutor(max_workers=len(targets)) as pool:
                futures = {peer: pool.submit(dependency, peer, port, trace, fault, path) for peer, port in targets.items()}
                children = {peer: task.result() for peer, task in futures.items()}
        status = 200 if all(c["status"] == 200 for c in children.values()) else 502
        if fault == "audit" and SERVICE.startswith("audit.") and self.path == "/chain":
            status = 503
        data = json.dumps({"service": SERVICE, "trace": trace, "dependencies": children}).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)


if __name__ == "__main__":
    server = http.server.ThreadingHTTPServer(("0.0.0.0", int(os.environ["PORT"])), Service)
    tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    tls.load_cert_chain("/run/secrets/tls.crt", "/run/secrets/tls.key")
    server.socket = tls.wrap_socket(server.socket, server_side=True)
    server.serve_forever()
