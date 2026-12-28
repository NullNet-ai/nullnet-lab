"""Contracts shared by the Swarm preset, Nullnet import and HTTP verifier."""
import asyncio
import ipaddress
import json
import os
import socket
import ssl
import threading
import urllib.request
import sys
import tempfile
import tomllib
import unittest
from pathlib import Path
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "src" / "deploy"))
import devmesh as mesh
import mesh_benchmark as bench
import mesh_direct as direct
import mesh_restart as restart
import mesh_sources as sources
import mesh_probe as probe


class DevelopmentMeshTests(unittest.TestCase):
    def setUp(self):
        mesh.stack = "nnlab-example"

    def test_billing_waits_for_local_backend_triggers(self):
        ports = set(sources.PORT.values()) - {sources.PORT["billing"]}
        def rules(values):
            return "\n".join(f"add nullnet_watched_ports {n}" for n in values)
        with patch.object(mesh, "cmd", return_value=rules(ports - {sources.PORT["web"]})) as cmd:
            self.assertFalse(sources.billing_ready())
            cmd.return_value = rules(ports | {12345})
            self.assertTrue(sources.billing_ready())
            self.assertTrue(sources.billing_ready("siblings"))
            self.assertFalse(sources.billing_ready("defaults"))
            cmd.return_value = rules({12345})
            self.assertTrue(sources.billing_ready("defaults"))
            self.assertFalse(sources.billing_ready("workers"))

    def test_missing_billing_triggers_prevent_starting_probes(self):
        with tempfile.TemporaryDirectory() as directory, patch.object(mesh, "root", Path(directory), create=True), \
                patch.object(mesh, "cmd", return_value=""), patch.object(mesh.time, "monotonic", side_effect=[0, 21]):
            with self.assertRaisesRegex(mesh.WaitTimeout, "billing backend trigger"):
                sources.collect("token", "local", "proxy")
            self.assertFalse(sources.marker("token", "go").exists())

    def test_mixed_policy_covers_every_selector_pair_on_both_paths(self):
        with patch.object(mesh, "root", Path("/mesh"), create=True):
            rows = tomllib.loads(sources.policy("run", "192.0.2.1", "192.0.2.2"))["services"]
        services = {row["name"]: row for row in rows}
        self.assertEqual(set(services), {mesh.domain(n) for n in mesh.MESH})
        self.assertEqual(len({s["port"] for s in rows}), 10)
        kinds = {"docker_container", "process_path"}
        selectors = {frozenset(kinds & s.keys()) for s in rows}
        self.assertEqual(len(selectors), 3)
        paths = set()
        for row in rows:
            self.assertEqual(set(row["backends"]), set(services) - {row["name"]})
            for peer in row["backends"]:
                target = services[peer]
                for src in [row["host_ip"]] if "host_ip" in row else ["192.0.2.1", "192.0.2.2"]:
                    if "host_ip" in target:
                        paths.add((frozenset(kinds & row.keys()), frozenset(kinds & target.keys()), src == target["host_ip"]))
        self.assertEqual(paths, {(a, b, same) for a in selectors for b in selectors for same in (True, False)})
        for default, allowed, denied, _ in sources.SIDES:
            group = [services[mesh.domain(n)] for n in (default, allowed, denied)]
            self.assertEqual(len({row["docker_container"] for row in group}), 1)
            self.assertEqual(len({row.get("process_path") for row in group}), 3)
            self.assertEqual(["egress_filter" in row for row in group], [False, False, True])

    def test_isolation_rotates_every_owner_and_blocks_every_pair(self):
        nodes = ["192.0.2.1", "192.0.2.2"]
        outcomes = {name: set() for name in mesh.MESH}
        for phase in sources.ROUNDS:
            with patch.object(mesh, "root", Path("/mesh"), create=True):
                config = tomllib.loads(sources.policy("run", *nodes, phase))
            services = {row["name"]: row for row in config["services"]}
            for name in mesh.MESH:
                service = services[mesh.domain(name)]
                allowed = bool(service["backends"])
                outcomes[name].add(allowed)
                if allowed:
                    self.assertEqual(set(service["backends"]), set(services) - {service["name"]})
                    self.assertNotIn("ingress_filter", service)
                    self.assertNotIn("egress_filter", service)
                else:
                    for key, field, ips in [("ingress", "src_ip", nodes), ("egress", "dst_ip", [mesh.SINK])]:
                        rule, = service[key + "_filter"]["block"]["groups"][0]
                        self.assertEqual(rule, dict(field=field, condition="contains", values=[x + "/32" for x in ips]))
                self.assertEqual(allowed, name not in sources.ROUNDS[phase])
            for side in sources.SIDES:
                self.assertEqual(len(sources.ALLOWED[phase].intersection(side[:3])), 1)
                self.assertEqual(len(sources.ALLOWED[phase].intersection([side[3], "cache"])), 1)
        self.assertTrue(all(result == {True, False} for result in outcomes.values()))

    def test_isolation_rejects_even_a_short_lived_tcp_connection(self):
        with socket.socket() as listener:
            listener.bind(("127.0.0.1", 0))
            listener.listen()
            with self.assertRaisesRegex(RuntimeError, "Forbidden TCP connection"):
                probe.deny(*listener.getsockname(), "token")
        with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as receiver:
            receiver.bind(("127.0.0.1", 0))
            with patch.object(socket, "create_connection", side_effect=ConnectionRefusedError):
                probe.deny(*receiver.getsockname(), "token")
            with patch.object(socket, "create_connection", side_effect=PermissionError):
                with self.assertRaises(PermissionError):
                    probe.deny(*receiver.getsockname(), "token")

    def test_udp_checks_connected_and_unconnected_fresh_sockets(self):
        with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as receiver:
            receiver.bind(("127.0.0.1", 0))
            receiver.settimeout(3)
            packets = []

            def receive():
                for _ in range(2):
                    payload, client = receiver.recvfrom(1024)
                    packets.append(payload)
                    receiver.sendto(payload + b":api:replica", client)

            thread = threading.Thread(target=receive)
            thread.start()
            with patch.object(probe, "udp_send", wraps=probe.udp_send) as send:
                replies = list(probe.udp_probe(*receiver.getsockname(), "api"))
                self.assertEqual([call.args[-1] for call in send.call_args_list], [False, True])
                self.assertIsNot(send.call_args_list[0].args[0], send.call_args_list[1].args[0])
            thread.join()
            self.assertEqual(replies, ["api:replica"] * 2)
            self.assertEqual(len(set(packets)), 2)

    def test_udp_receiver_records_a_leak_even_when_the_reply_is_lost(self):
        class Receiver:
            def setsockopt(self, *args):
                pass

            def recvmsg(self, size, control):
                return b"token:deny:trace", [(socket.IPPROTO_IP, probe.IP_PKTINFO, bytes(12))], 0, ("127.0.0.1", 1234)

            def sendmsg(self, payload, control, flags, client):
                raise OSError("reply lost")

        leaks = threading.Event()
        with self.assertRaisesRegex(OSError, "reply lost"):
            probe.udp_listener(Receiver(), "api", "task", "token", leaks)
        self.assertTrue(leaks.is_set())

    def test_udp_egress_leak_fails_and_is_cleaned_on_stop_or_abort(self):
        token = "a" * 32
        with tempfile.TemporaryDirectory() as directory, patch.object(mesh, "cmd", return_value=""), \
                patch.object(mesh, "root", Path(directory), create=True):
            marker = mesh.root / f"{token}-sources.udp-leak"
            marker.touch()
            with self.assertRaisesRegex(RuntimeError, "Forbidden UDP packet"):
                mesh.main("stop-sink", [token + "-sources"])
            self.assertFalse(marker.exists())
            marker.touch()
            mesh.main("stop-fixtures", [token])
            self.assertFalse(marker.exists())

    def test_udp_backend_must_match_tcp_replica(self):
        body = json.dumps(dict(service="api", task="worker-b", trace="known"))
        with patch.object(probe, "udp_probe", return_value=["api:worker-a", "api:worker-b"]), \
                patch.object(probe.uuid, "uuid4") as challenge, patch.object(probe.http.client, "HTTPConnection") as conn:
            challenge.return_value.hex = "known"
            response = conn.return_value.getresponse.return_value
            response.status = 200
            response.read.return_value = body
            with self.assertRaisesRegex(RuntimeError, "disagrees with TCP"):
                probe.probe("api", 18200, "127.0.0.1", "token")

    def test_udp_denial_fails_on_any_reply(self):
        with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as receiver:
            receiver.bind(("127.0.0.1", 0))
            receiver.settimeout(3)

            def reflect():
                for _ in range(2):
                    payload, client = receiver.recvfrom(1024)
                    receiver.sendto(payload, client)

            thread = threading.Thread(target=reflect)
            thread.start()
            with patch.object(socket, "create_connection", side_effect=ConnectionRefusedError):
                with self.assertRaisesRegex(RuntimeError, "Forbidden UDP reply"):
                    probe.deny(*receiver.getsockname(), "token")
            thread.join()

    def test_empty_ingress_denial_keeps_http_status(self):
        with patch.object(mesh, "cmd", return_value="403"), patch.object(mesh, "root", Path("/mesh"), create=True):
            self.assertEqual(mesh.https_response("app", 443, "proxy", "client", "trace", "health"), ("", "403"))

    def test_isolation_counts_updated_denials_and_rejects_new_sessions(self):
        nodes = ["192.0.2.1", "192.0.2.2"]
        rows = [dict(id=1, direction="ingress", service=mesh.domain(n), peer_ip=ip, blocked=True, last_seen=100)
                for n in sources.ROUNDS["workers"] for ip in nodes]
        with patch.object(mesh, "api"), patch.object(mesh, "session_rows", return_value=rows), \
                patch.object(mesh, "wait_for", side_effect=lambda check, *a, **kw: self.assertTrue(check())):
            sources.verify_isolation("workers", *nodes, 100, 50)
            rows[0]["last_seen"] = 99
            with self.assertRaises(AssertionError):
                sources.verify_isolation("workers", *nodes, 100, 50)
            for direction in ("backend", "egress", "ingress"):
                rows[0].update(blocked=False, id=51, direction=direction)
                with self.assertRaisesRegex(RuntimeError, f"Forbidden {direction}"):
                    sources.verify_isolation("workers", *nodes, 100, 50)

    def test_mixed_worker_and_replica_evidence(self):
        nodes = ["192.0.2.1", "192.0.2.2"]
        reports = []
        replicas = {"billing": ["b1", "b2", "b3"], "cache": nodes}
        for side, node in zip(sources.SIDES, nodes):
            for name in side:
                replicas[name] = [node if name in sources.HOST else side[0]]
        for i, side in enumerate(sources.SIDES):
            rows = []
            for name in (*side, "cache", "billing"):
                tasks = replicas[name]
                if name == "billing":
                    tasks = tasks[:1] if i == 0 else tasks[1:]
                if name == "cache":
                    tasks = [nodes[i]]
                for task in tasks:
                    replies = {mesh.domain(n): ids[len(rows) % len(ids)] for n, ids in replicas.items() if n != name}
                    rows.append((name, task, False, replies))
                    if name in sources.EXTRA:
                        rows.append((name, task, True, replies))
            reports.append((rows, dict(replicas)))
        sources.validate(reports, *nodes)
        paths = sources.expected_paths(reports, *nodes, nodes[1], "traffic")
        self.assertEqual(len(paths), 137)
        self.assertEqual(len(sources.expected_paths(reports, *nodes, nodes[1], "egress")), 11)
        for task in ("b2", "b3"):
            self.assertIn(("backend", mesh.domain("billing"), mesh.domain("web"), nodes[1] + "/" + task), paths)
        reports[1][0].pop()
        with self.assertRaisesRegex(RuntimeError, "billing replicas"):
            sources.validate(reports, *nodes)

    def test_mixed_rejects_successful_egress_for_blocked_sibling(self):
        with self.assertRaisesRegex(RuntimeError, "Forbidden egress"):
            sources.session_path({"direction": "egress", "service": mesh.domain("inventory"),
                                  "peer_ip": mesh.SINK, "detail": {}})

    def test_slow_client_does_not_block_other_fixture_tls_handshakes(self):
        with patch.dict(os.environ, SERVICE="audit", TASK_ID="test-task", DEPENDENCIES="{}", PEERS="{}"), \
             patch.object(ssl, "create_default_context"):
            import mesh_service
        with tempfile.TemporaryDirectory() as directory:
            key, cert = [Path(directory) / name for name in ("key.pem", "cert.pem")]
            mesh.cmd("openssl", "req", "-x509", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:P-256",
                     "-nodes", "-keyout", key, "-out", cert, "-subj", "/CN=localhost",
                     "-addext", "subjectAltName=IP:127.0.0.1", "-days", "1")
            with mesh_service.https_server(("127.0.0.1", 0), cert, key) as server:
                thread = threading.Thread(target=server.serve_forever)
                thread.start()
                try:
                    with socket.create_connection(server.server_address):
                        url = f"https://127.0.0.1:{server.server_port}/health"
                        with urllib.request.urlopen(url, context=ssl.create_default_context(cafile=cert), timeout=3) as r:
                            body = json.load(r)
                            self.assertEqual((r.status, body["service"], body["tls"]), (200, "audit", True))
                        with urllib.request.urlopen(url.replace("https:", "http:"), timeout=3) as r:
                            self.assertIs(json.load(r)["tls"], False)
                        payload = b'{"path":"/health","trace":"wire-test"}'
                        with patch.dict(os.environ, INGRESS_PROTOCOL="tcp"), socket.create_connection(server.server_address, 3) as tcp:
                            tcp.sendall(payload + b"\n")
                            with tcp.makefile("rb") as stream:
                                status, body = json.loads(stream.readline())
                            self.assertEqual((status, body["trace"]), (200, "wire-test"))
                        with mesh_service.socketserver.ThreadingUDPServer(("127.0.0.1", 0), mesh_service.Datagram) as udp:
                            receiver = threading.Thread(target=udp.handle_request)
                            receiver.start()
                            with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as client:
                                client.settimeout(3)
                                client.sendto(payload, udp.server_address)
                                status, body = json.loads(client.recv(65535))
                            receiver.join()
                            self.assertEqual((status, body["trace"]), (200, "wire-test"))
                finally:
                    server.shutdown()
                    thread.join()

    def test_evidence_reads_older_pages_and_stops_at_watermark(self):
        pages = [{"sessions": [{"id": 5}], "next_before_id": 5},
                 {"sessions": [{"id": 4}, {"id": 3}], "next_before_id": 3}]
        def request(path):
            if len(pages) == 1:
                self.assertTrue(path.endswith("before_id=5"))
            return json.dumps(pages.pop(0))
        self.assertEqual(list(mesh.session_rows(request, 100, 3)), [{"id": 5}, {"id": 4}])

    def test_listener_readiness_requires_all_ports_owned_by_the_proxy(self):
        def sockets(ports, pid):
            return "\n".join(f"LISTEN 0 128 0.0.0.0:{port} *:* users:((proxy,pid={pid},fd=4))" for port in ports)
        tcp, udp = sockets([443, 20449], 12), sockets([20452], 12)
        with patch.object(mesh, "cmd", side_effect=["12", tcp, sockets([20452], 112), "12", tcp, udp]), \
             patch.object(mesh.time, "sleep") as wait:
            mesh.wait_for_listeners()
            wait.assert_called_once()

    def test_native_gateway_requires_shared_forwarding_and_masquerading(self):
        rules = [f"-A FORWARD -m devgroup --{d}-group 0x4e000000/0xffc00000 -j ACCEPT"
                 for d in ("src", "dst")]
        objects = [{"map": {"name": name}} for name in ("backend", "fallback", "outbound")]
        objects.append({"set": {"name": "gateways"}})
        with patch.object(restart, "nft", return_value=objects):
            for rule in rules:
                with self.assertRaisesRegex(RuntimeError, "Missing shared forwarding"):
                    restart.native_nat([rule])
            with self.assertRaisesRegex(RuntimeError, "masquerade"):
                restart.native_nat(rules)
            objects.append({"rule": {"chain": "post", "expr": [
                {"match": {"op": "==", "left": {"&": [
                    {"payload": {"protocol": "ip", "field": "saddr"}}, "255.255.255.248"]},
                    "right": "@gateways"}}, {"masquerade": None}]}})
            restart.check_idle_nat(rules)
            objects[3]["set"]["elem"] = ["10.0.17.136"]
            with self.assertRaisesRegex(RuntimeError, "Retired nullnet_nat gateways"):
                restart.check_idle_nat(rules)
            del objects[3]
            with self.assertRaisesRegex(RuntimeError, "Missing nullnet_nat set gateways"):
                restart.native_nat(rules)

    def test_idle_rejects_each_native_translation(self):
        for name in ("backend", "fallback", "outbound", "gateways"):
            with self.subTest(name=name), patch.object(restart, "native_nat", return_value={name: ["stale"]}):
                with self.assertRaisesRegex(RuntimeError, f"Retired nullnet_nat {name}"):
                    restart.check_idle_nat([])

    def test_gateway_tracks_only_the_selected_subnet_and_bridge(self):
        link = {"ifname": "br_561_s", "group": str(0x4e000000 + 1122)}
        gateways = ["10.0.17.144"]
        with patch.object(restart, "native_nat", return_value={"gateways": gateways}), patch.object(mesh, "cmd") as cmd:
            cmd.return_value = json.dumps([link])
            with self.assertRaisesRegex(RuntimeError, "missing before restart"):
                restart.check_gateway(561, True)
            gateways.append("10.0.17.136")
            restart.check_gateway(561, True)
            cmd.return_value = "[]"
            with self.assertRaisesRegex(RuntimeError, "survived retirement"):
                restart.check_gateway(561, False)
            gateways.pop()
            restart.check_gateway(561, False)
            cmd.return_value = json.dumps([link])
            with self.assertRaisesRegex(RuntimeError, "survived retirement"):
                restart.check_gateway(561, False)
            link["group"] = "0"
            cmd.return_value = json.dumps([link])
            gateways.append("10.0.17.136")
            with self.assertRaisesRegex(RuntimeError, "Incorrect gateway link group"):
                restart.check_gateway(561, True)

    def test_restart_tracks_both_colocated_gateways(self):
        common = {"blocked": False, "service": mesh.domain("catalog")}
        rows = [dict(common, direction="egress", net_id=net, peer_ip=mesh.SINK,
                     detail={"node_ip": "manager"}) for net in (21, 22)]
        rows.extend([dict(common, direction="ingress", net_id=23, peer_ip="proxy", id=42),
                     dict(common, direction="backend", net_id=24)])
        with patch.object(mesh, "api", return_value=lambda _: json.dumps({"sessions": rows})):
            self.assertEqual(restart.active_edges("catalog", "manager", "proxy"),
                             ([21, 22, 23, 24], [21, 22], 42))

    def test_proxy_restart_requires_the_original_session_to_close(self):
        pages = [{"id": 42}, {"id": 41, "ended_at": 100}, {"id": 42, "ended_at": 101}]
        def request(path):
            self.assertTrue(path.endswith("before_id=43&limit=1"))
            return json.dumps({"sessions": [pages.pop(0)]})
        def check_until_closed(check, *_, **kwargs):
            self.assertFalse(check())
            self.assertFalse(check())
            self.assertTrue(check())
        with patch.object(sys, "argv", ["mesh_restart.py", mesh.stack, "ingress-retired", "42"]), \
             patch.object(mesh, "api", return_value=request), patch.object(mesh, "wait_for", check_until_closed):
            self.assertTrue(restart.main())

    def test_recovery_excludes_old_and_other_proxy_transitions(self):
        transitions = [{"age_ms": 600, "state": "normal", "source_proxy": "a"},
                       {"age_ms": 310, "state": "normal", "source_proxy": "b"},
                       {"age_ms": 450, "state": "multiplexing", "source_proxy": "a"},
                       {"age_ms": 320, "state": "recovery", "source_proxy": "a"}]
        self.assertEqual(bench.recovery_states({"recent_states": transitions}, 500, "a"), ["multiplexing", "recovery"])

    def test_recovery_rejects_a_relapse_or_a_brief_final_normal_sample(self):
        def result(states):
            rows = [{"ip": "a", "ingress_control": {"state": states[-1][0], "state_age_ms": states[-1][1],
                     "recent_states": [{"source_proxy": "a", "state": state, "age_ms": age} for state, age in states]}}]
            return bench.recovery_result(rows, 100, 50, 65, 35, "a")
        cycle = [("multiplexing", 45000), ("recovery", 30000), ("normal", 20000)]
        self.assertTrue(result(cycle)["recovered"])
        self.assertFalse(result(cycle[:2] + [("normal", 100)])["recovered"])
        self.assertFalse(result(cycle + [("multiplexing", 19000), ("recovery", 17000), ("normal", 10000)])["recovered"])

    def test_policy_matches_tasks_and_all_edges_are_reachable(self):
        policy = tomllib.loads(mesh.policy())["services"]
        with tempfile.TemporaryDirectory() as directory:
            mesh.root = Path(directory)
            for file in ["service.py", "ca.pem"] + [
                name + suffix for name in mesh.MESH for suffix in ["-crt.pem", "-key.pem"]
            ]:
                (mesh.root / file).write_text(file)
            mesh.nodes = {"192.0.2.10": {"ID": "mgr"}, "192.0.2.11": {"ID": "wrk"}}
            services = mesh.compose(*mesh.nodes)["services"]
        self.assertEqual(len(services), 10)
        self.assertRegex(mesh.IMAGE, r"@sha256:[0-9a-f]{64}$")
        self.assertEqual({spec["image"] for spec in services.values()}, {mesh.IMAGE})
        self.assertEqual(len(mesh.MANAGER), 5)
        self.assertEqual(set(mesh.PORT.values()), {row["port"] for row in policy})
        self.assertEqual([r["protocol"] for r in policy].count("http"), 8)
        self.assertEqual({mesh.PROTOCOL["web"], mesh.PROTOCOL["api"]}, {"http"})
        for row in policy:
            name = row["name"].split(".")[0]
            spec = services[name]
            self.assertEqual(row["docker_container"], mesh.stack + "_" + name)
            self.assertEqual(row["backends"], list(json.loads(spec["environment"]["PEERS"])))
            if row["protocol"] == "http":
                self.assertNotIn("listen_port", row)
            else:
                self.assertEqual(row["protocol"], {"orders": "tcp", "ledger": "udp"}[name])
                self.assertEqual(row["listen_port"], mesh.INGRESS[name])
            for outgoing in [mesh.PEERS[name], [n for n in mesh.ENTRIES if name in mesh.PEERS[n]]]:
                self.assertEqual({peer in mesh.MANAGER for peer in outgoing}, {True, False})
            self.assertEqual(spec["networks"], [name])
            role = "mgr" if name in mesh.MANAGER else "wrk"
            if name in ("billing", "cache"):
                self.assertEqual(spec["deploy"]["replicas"], 3 if name == "billing" else 2)
                self.assertEqual(spec["deploy"]["placement"]["max_replicas_per_node"], 2 if name == "billing" else 1)
            else:
                self.assertEqual(spec["deploy"]["replicas"], 2 if name == "catalog" else 1)
                self.assertEqual(spec["deploy"]["placement"]["constraints"], ["node.id==" + role])
        seen = set()
        def walk(name, path):
            self.assertNotIn(name, path)
            seen.add(name)
            for dep in mesh.MESH[name]:
                walk(dep, path | {name})
        for entry in mesh.ENTRIES:
            walk(entry, set())
        self.assertEqual(seen, set(services))

    def test_replica_layout_allows_either_node_to_host_the_billing_pair(self):
        for role in ("manager", "worker"):
            base = mesh.Counter({name: 1 for name in mesh.MESH if mesh.placed_on(name, role)})
            if role == "manager":
                base["catalog"] = 2
            for billing in (1, 2):
                counts = base.copy()
                counts["billing"] = billing
                mesh.validate_local_counts(counts, role)
            for service, invalid in [("billing", 3), ("billing", 0), ("cache", 2),
                                     ("catalog", 1)]:
                with self.subTest(role=role, service=service, count=invalid), self.assertRaises(RuntimeError):
                    counts = base.copy()
                    counts[service] = invalid
                    mesh.validate_local_counts(counts, role)

    def test_each_replica_requires_its_own_ingress_backend_and_egress_evidence(self):
        tasks = {f"{name}-{ip}": (mesh.domain(name), ip)
                 for name in mesh.MESH for role, ip in (("manager", "m"), ("worker", "w")) if mesh.placed_on(name, role)}
        tasks["catalog-m2"] = (mesh.domain("catalog"), "m")
        tasks["billing-w2"] = (mesh.domain("billing"), "w")
        observed = {("ingress", "client", task) for task in tasks} | {("egress", task, mesh.SINK) for task in tasks}
        observed.update(("backend", src, dst) for src, (name, _) in tasks.items() for dst, (peer, _) in tasks.items()
                        if peer.split(".")[0] in mesh.PEERS[name.split(".")[0]])
        self.assertEqual(mesh.replica_coverage(tasks, observed, "m")["missing"], [])
        for direction, index in [("ingress", 2), ("backend", 2), ("backend", 1), ("egress", 1)]:
            with self.subTest(direction=direction, index=index):
                subset = {edge for edge in observed if not (edge[0] == direction and edge[index] == "billing-w2")}
                self.assertTrue(any("billing-w2" in failure for failure in mesh.replica_coverage(tasks, subset, "m")["missing"]))

    def test_macsec_requires_encryption_and_decryption_on_both_endpoints(self):
        before = {"42/c": [1, 17, 88], "42/s": [2, 29, 99]}
        for key, column in [("42/c", 1), ("42/c", 2), ("42/s", 1), ("42/s", 2)]:
            after = {"42/c": [1, 18, 89], "42/s": [2, 30, 100]}
            self.assertEqual(mesh.endpoint_pairs(mesh.advancing_links(before, after)), {"42"})
            after[key][column] = before[key][column]
            self.assertFalse(mesh.endpoint_pairs(mesh.advancing_links(before, after)))
        self.assertFalse(mesh.endpoint_pairs({"42/c", "43/s"}))

    def test_recreated_link_counts_only_packets_on_new_interface(self):
        before = {"42": [10, 100, 200]}
        self.assertEqual(mesh.advancing_links(before, {"42": [11, 1, 1]}), {"42"})
        self.assertFalse(mesh.advancing_links(before, {"42": [11, 0, 1]}))
        self.assertFalse(mesh.advancing_links(before, before))

    def test_snapshot_reads_uncached_shards_and_keeps_generations_separate(self):
        from contextlib import nullcontext
        import struct
        wire = (9 << 24) | (7 << 3) | 1
        maps = [{"name": name, "id": fd, "type": kind} for name, fd, kind in (
            ("TX", 1, "hash"), ("RX", 2, "hash"), ("POLICY_TX", 3, "hash_of_maps"),
            ("POLICY_RX", 4, "hash_of_maps"), ("POLICY_TX", 10, "hash"))]

        def batches(lib, fd, key_type, size, flags=0):
            if fd in (3, 4):
                ids = [10, 11] if fd == 3 else [12, 13]
                yield [0, 1], struct.pack("=II", *ids), 2
            elif fd in (1, 2, 10, 12):
                self.assertEqual(flags, 4)
                value = bytearray(size)
                struct.pack_into("=Q", value, 40, fd)
                key = {1: 5, 2: 4, 10: wire, 12: wire + 2}[fd]
                yield [key], value, 1
            elif fd == 13:
                yield [wire - (1 << 24) + 2], bytes(size), 1

        with patch.object(mesh, "client_maps", return_value=maps), patch.object(mesh.ctypes, "CDLL"), \
             patch.object(mesh, "map_fd", side_effect=lambda _, fd: nullcontext(None if fd == 11 else fd)), \
             patch.object(mesh, "check_map_layout"), patch.object(mesh, "map_batches", side_effect=batches):
            self.assertEqual(mesh.crypto_snapshot(), {"2/c": [0, 1, 2], "7/c": [9, 10, 12]})

    def test_forwarding_check_requires_reciprocal_rules_in_one_generation(self):
        import ctypes
        import struct
        def row(own, peer, gen, transport):
            key = (ctypes.c_uint64 * 1).from_buffer_copy(struct.pack("=II", 20, peer))
            rule = struct.pack("=Q9I", gen, 7, own, peer, 42, 42, transport, 0, 20, 1)
            return key, rule.ljust(56, b"\0"), 1
        for generation, expected in ((4, {7}), (5, set())):
            with patch.object(mesh.ctypes, "CDLL"), patch.object(mesh, "leaf_maps", return_value=[("POLICY_OUT", 9)]), \
                 patch.object(mesh, "check_map_layout"), patch.object(mesh, "map_batches", return_value=[
                     row(101, 103, 4, 30), row(103, 101, generation, 31)]), \
                 patch.object(socket, "if_indextoname", side_effect={30: "nnp_m1s", 31: "nnp_m1c"}.__getitem__):
                self.assertEqual(restart.direct_pairs(), expected)

    def test_cleanup_rejects_an_empty_published_forwarding_shard(self):
        from contextlib import nullcontext
        import ctypes
        import errno
        maps = [{"name": "POLICY_OUT", "type": "hash_of_maps", "id": 3, "bytes_key": 4}]
        with patch.object(mesh, "client_maps", return_value=maps), patch.object(mesh.ctypes, "CDLL") as lib, \
             patch.object(mesh, "map_fd", return_value=nullcontext(3)):
            get_key = lib.return_value.bpf_map_get_next_key
            get_key.return_value = 0
            self.assertFalse(mesh.crypto_quiet())
            get_key.return_value = -1
            with patch.object(ctypes, "get_errno", return_value=errno.ENOENT):
                self.assertTrue(mesh.crypto_quiet())
            maps.append({"name": "POLICY_OUT", "type": "hash", "id": 4, "bytes_key": 8})
            with patch.object(ctypes, "get_errno", return_value=errno.ENOENT):
                self.assertFalse(mesh.crypto_quiet())

    def test_cross_crypto_matches_edge_generation_and_opposite_endpoint(self):
        def samples(key, generation, tx, rx):
            return [{"crypto": {}}, {"crypto": {key: [generation, tx, rx]}}]
        left = samples("7/c", 11, 4, 3)
        self.assertEqual(mesh.cross_crypto(left, samples("7/s", 11, 3, 4)), {"7"})
        for other in [("7/c", 11, 3, 4), ("8/s", 11, 3, 4), ("7/s", 12, 3, 4), ("7/s", 11, 0, 4)]:
            self.assertFalse(mesh.cross_crypto(left, samples(*other)))

    def test_verifier_requires_actual_child_status_and_trace(self):
        leaf = {"service": mesh.domain("audit"), "trace": "r", "dependencies": {}}
        ledger = {"service": mesh.domain("ledger"), "trace": "r", "dependencies": {
            mesh.domain("audit"): {"status": 503, "result": leaf}}}
        self.assertEqual(mesh.check_tree(ledger, "ledger", "r", True), 502)
        with self.assertRaises(ValueError):
            mesh.check_tree(ledger, "ledger", "r", False)
        with self.assertRaises(ValueError):
            mesh.check_tree(leaf, "audit", "different request", False)
        ledger["dependencies"].clear()
        with self.assertRaises(ValueError):
            mesh.check_tree(ledger, "ledger", "r", True)


class BenchmarkTests(unittest.TestCase):
    def test_direct_requires_a_stopped_process_even_when_systemd_reports_failed(self):
        for state, pid, stopped in [("inactive", 0, True), ("failed", 0, True),
                                    ("failed", 123, False), ("activating", 0, False),
                                    ("active", 123, False)]:
            with self.subTest(state=state, pid=pid), patch.object(
                    mesh, "cmd", return_value=f"ActiveState={state}\nMainPID={pid}"):
                self.assertEqual(direct.units_in_state(["nullnet-proxy"], "inactive"), stopped)

    def test_benchmark_memory_headroom(self):
        with patch.object(Path, "read_text", return_value="MemTotal: 8388608 kB\nMemAvailable: 524288 kB\n"):
            with self.assertRaisesRegex(RuntimeError, "512 MiB available, 1024 MiB required"):
                bench.available_memory(bench.PREFLIGHT_MEMORY_MIB)
            self.assertEqual(bench.available_memory(bench.RUNNING_MEMORY_MIB), 512)
        with patch.object(Path, "read_text", return_value="MemAvailable: 131072 kB\n"):
            with self.assertRaisesRegex(RuntimeError, "128 MiB available, 256 MiB required"):
                bench.available_memory(bench.RUNNING_MEMORY_MIB)

    def test_cold_clients_unique_within_each_stage(self):
        pool = ipaddress.ip_network("127.64.0.0/16")
        async def run():
            seen = []
            async def ok(proxy, service, name, context, source, trace):
                seen.append(source)
            with patch.object(bench, "https", ok), patch.object(bench.ssl, "create_default_context"):
                mesh.root = Path(".")
                mesh.stack = "test"
                for _ in range(2):
                    await bench.load("127.0.0.1", "api", pool, 4, 1, bench.time.monotonic())
            self.assertEqual(len(set(seen[:4])), 4)
            self.assertEqual(seen[:4], seen[4:])
        asyncio.run(run())

    def test_fixed_load_cancels_pending_requests_on_failure(self):
        async def run(warm):
            cancelled = asyncio.Event()
            async def https(*args):
                tag = args[-1]
                if tag == "prime":
                    return
                if tag.endswith("-1"):
                    raise ValueError("invalid response")
                try:
                    await asyncio.sleep(10)
                finally:
                    cancelled.set()
            with patch.object(bench, "https", https), patch.object(bench.ssl, "create_default_context"):
                mesh.root = Path(".")
                with self.assertRaisesRegex(bench.FixedTrialFailed, "invalid response"):
                    await asyncio.wait_for(bench.load("host", "api", ipaddress.ip_network("127.64.0.0/16"),
                        20, 120, bench.time.monotonic()+0.1, warm=warm, fixed=True), timeout=2)
            self.assertTrue(cancelled.is_set())
        for warm in (False, True):
            asyncio.run(run(warm))

    def test_fixed_load_fails_on_skipped_arrival_or_cold_deadline(self):
        async def run():
            async def stalled(*args):
                await asyncio.sleep(10)
            with patch.object(bench, "https", stalled), patch.object(bench.ssl, "create_default_context"):
                mesh.root = Path(".")
                for delay, reason in [(0.5, "scheduler late"), (0, "missed 2s")]:
                    with self.assertRaisesRegex(bench.FixedTrialFailed, reason):
                        await asyncio.wait_for(bench.load("host", "api", ipaddress.ip_network("127.64.0.0/16"),
                            4, 120, bench.time.monotonic()-delay, fixed=True), timeout=3)
        asyncio.run(run())

    def test_fixed_control_fails_on_current_or_recent_mode_violation(self):
        for guard, elapsed, mode, history, mux, dedicated in [
            ("cold", 5, "multiplexing", [], 1, 0),
            ("cold", 5, "normal", [{"state":"recovery", "age_ms":1000}], 0, 1),
            ("multiplexed", 65, "normal", [], 1, 1),
        ]:
            node = {"ip":"host", "ingress_control":{"state":mode, "recent_states":history},
                    "ingress_groups":{"multiplexed":mux, "dedicated":dedicated},
                    "pressure_windows":[], "setup_pressure_windows":[]}
            with patch.object(mesh, "api", return_value=lambda _: json.dumps([node])), \
                 patch.object(bench.time, "monotonic", return_value=elapsed):
                with self.assertRaises(bench.FixedTrialFailed):
                    bench.observe("host", "host", 120, 0, guard)

    def test_finish_removes_only_the_trial_files_and_checks_idle_state(self):
        token = "1" * 32
        with tempfile.TemporaryDirectory() as directory, patch.object(mesh, "root", Path(directory)), \
                patch.object(mesh, "cmd", return_value="") as cmd, patch.object(restart, "bpf_objects") as bpf:
            own = [mesh.root / f"benchmark-{token}-{name}.json" for name in ("web", "api")]
            other = mesh.root / ("benchmark-" + "2"*32 + "-web.json")
            for path in [*own, other]:
                path.touch()
            self.assertTrue(bench.finish_trial(token))
            self.assertTrue(other.exists())
            self.assertFalse(any(path.exists() for path in own))
            self.assertIn(f"nnlab-op-{token}-*.service", cmd.call_args.args)
            bpf.assert_called_once()
            (mesh.root / "benchmark-limits.json").write_text(json.dumps([token, {}]))
            with self.assertRaisesRegex(RuntimeError, "still owns"):
                bench.finish_trial(token)

    def test_scout_excludes_https_completed_after_the_offer_window(self):
        pool = ipaddress.ip_network("127.64.0.0/16")
        endpoint = {"opened": {"1": 0}, "closed": {"1": 63}}
        telemetry = {"since": 0, "samples": [[0, "normal"], [10, "normal"]], "idle": True}
        history = {"sessions": [{"blocked": False, "peer_ip": str(pool[1]), "net_id": 1,
                                 "started_at": 1, "ended_at": 63}], "next_before_id": None}
        data = [{"ok": [0], "in_window": 0}, endpoint, endpoint, telemetry]
        with patch.object(mesh, "api", return_value=lambda _: json.dumps(history)), \
             patch.object(Path, "read_text", return_value=json.dumps(data)):
            row = bench.summarize("api", pool, 1, 10, Path("trial"))
        self.assertEqual(row["clients"], 1)
        self.assertEqual(row["delivered_rate"], 0)

    def test_warm_confirmation_requires_one_network_on_both_paths_for_the_timed_window(self):
        pool = ipaddress.ip_network("127.64.0.0/16")
        history = {"sessions": [{"peer_ip": str(pool[1]), "net_id": 1, "started_at": 1,
                                 "ended_at": 180, "blocked": False}], "next_before_id": None}
        telemetry = {"since": 0, "idle": True}
        endpoint = {"opened": {"1": -2}, "closed": {"1": 180}}
        warm = {"failed": 0, "min_window_rps": 1}
        with patch.object(mesh, "api", return_value=lambda _: json.dumps(history)):
            for opened, failed, expected in [(-1, 0, True), (2, 0, False), (-1, 1, False)]:
                with self.subTest(opened=opened, failed=failed):
                    load = {"ok": [0], "warm": dict(warm, failed=failed)}
                    task = dict(endpoint, opened={"1": opened})
                    with patch.object(Path, "read_text", return_value=json.dumps([load, endpoint, task, telemetry])):
                        row = bench.summarize("api", pool, 1, 120, Path("trial"))
                    self.assertTrue(row["drained"])
                    self.assertEqual(row["complete"], expected)

    def test_shared_network_requires_both_teardowns_and_counts_only_once(self):
        pool = ipaddress.ip_network("127.64.0.0/16")
        mesh.stack = "test"
        samples = [[s, "multiplexing", 0, 0, 1, 0] for s in range(121)]
        samples.append([300, "normal", 0, 0, 0, 0])
        observed = {"since": 100, "samples": samples, "pending": {"20": [0]*3, "30": [0]*2}, "idle": True, "transitions": ["multiplexing"], "normal_in_window": False}
        response = {"sessions": [
            {"peer_ip": str(pool[i+1]), "net_id": 42, "started_at": 101, "ended_at": 399, "blocked": False}
            for i in range(120)], "next_before_id": None}
        load = {"ok": list(range(120)), "errors": [], "missed": 0, "latency": bench.cold_latency([0.1] * 120)}
        side = {"opened": {"42": 0.1}, "closed": {"42": 299}}
        with tempfile.TemporaryDirectory() as directory, patch.object(mesh, "api", return_value=lambda _: json.dumps(response)):
            path = Path(directory) / "samples.json"
            path.write_text(json.dumps([load, side, side, observed]))
            row = bench.summarize("api", pool, 1, 120, path)
            self.assertEqual((row["clients"], row["cycles"], row["window_cycles"]), (120, 1, 0))
            self.assertTrue(row["drained"])
            self.assertTrue(row["assisted"])
            load["latency"] = bench.cold_latency([0.1] * 119 + [2.00001])
            path.write_text(json.dumps([load, side, side, observed]))
            delayed = bench.summarize("api", pool, 1, 120, path)
            self.assertTrue(delayed["bounded_inventory"])
            self.assertFalse(delayed["stable"])
            self.assertEqual(delayed["latency"]["over_2s"], 1)
            load["latency"] = bench.cold_latency([2.0] * 120)
            observed["normal_in_window"] = True
            path.write_text(json.dumps([load, side, side, observed]))
            self.assertFalse(bench.summarize("api", pool, 1, 120, path)["assisted"])
            path.write_text(json.dumps([load, side, {"opened": side["opened"], "closed": {}}, observed]))
            row = bench.summarize("api", pool, 1, 120, path)
            self.assertEqual(row["cycles"], 0)
            self.assertFalse(row["drained"])


    def test_only_cycles_completed_in_the_second_minute_count(self):
        pool = ipaddress.ip_network("127.64.0.0/16")
        ids = ["1", "2", "3", "4", "5"]
        side = {"encrypted": ["1", "3", "99"], "opened": dict.fromkeys(ids, 1), "closed": dict(zip(ids, [59, 61, 85, 120, 121]))}
        load = {"ok": list(range(5)), "errors": [], "missed": 0}
        samples = [[s, "normal", 0, 0, 0, 1] for s in range(122)]
        telemetry = {"since": 0, "samples": samples, "pending": {"20": [0]*3, "30": [0]*2}, "transitions": [], "normal_in_window": True, "idle": True}
        rows = [{"peer_ip": str(pool[i+1]), "net_id": net, "started_at": 1, "ended_at": 121,
                 "blocked": False} for i, net in enumerate(ids)]
        with tempfile.TemporaryDirectory() as directory, patch.object(mesh, "api", return_value=lambda _: json.dumps({"sessions": rows, "next_before_id": None})):
            path = Path(directory) / "samples.json"
            path.write_text(json.dumps([load, side, side, telemetry]))
            row = bench.summarize("api", pool, 1, 120, path)
        self.assertEqual((row["seconds"], row["cycles"], row["window_cycles"]), (60, 5, 3))
        self.assertEqual(row["encrypted_networks_sampled"], 2)
        self.assertEqual(row["windows"], [0.05, 0.05, 0.05])

    def test_normal_control_needs_one_network_and_timely_https_per_client(self):
        pool = ipaddress.ip_network("127.64.0.0/16")
        samples = [[s, "normal", 0, 0, 0, 1] for s in range(121)]
        health = {"since": 0, "samples": samples, "pending": {"20": [0]*3, "30": [0]*2}, "transitions": [], "normal_in_window": True, "idle": True}
        rows = [{"peer_ip": str(pool[i+1]), "net_id": i, "started_at": i, "ended_at": i+60,
                 "blocked": False} for i in range(120)]
        side = {"opened": {str(i): i + 0.1 for i in range(120)},
                "closed": {str(i): i + 60.1 for i in range(120)}}
        load = {"ok": list(range(120)), "errors": [], "missed": 0,
                "latency": bench.cold_latency([2.0] * 120)}
        def summarize():
            data = [load, side, side, health]
            with patch.object(Path, "read_text", return_value=json.dumps(data)):
                return bench.summarize("api", pool, 1, 120, Path("trial"))
        with patch.object(mesh, "api", return_value=lambda _: json.dumps({"sessions": rows, "next_before_id": None})):
            self.assertTrue(summarize()["normal"])
            rows[-1]["net_id"] = 118
            self.assertFalse(summarize()["normal"])
            rows[-1]["net_id"] = 119
            load["latency"] = bench.cold_latency([0.1] * 119 + [2.01])
            self.assertFalse(summarize()["normal"])

    def test_pending_uses_elapsed_work_and_clips_partial_windows(self):
        # The window straddles the boundary. Half its 2s of work falls in each second.
        w = dict(age_ms=500, duration_ms=1000, arrivals=500, completions=400,
                 mean_wait_us=800, mean_setup_us=4000)
        self.assertAlmostEqual(bench.mean_pending([w], [w], 82, 80, 81), 1)
        self.assertAlmostEqual(bench.mean_pending([w], [w], 82, 81, 82), 1)
        self.assertIsNone(bench.mean_pending([], [w], 82, 80, 81))
        self.assertIsNone(bench.mean_pending([w], [w], 82, 60, 80))

    def test_observer_distinguishes_sampling_bursts_from_sustained_growth(self):
        def observe(growing):
            def request(_):
                t = next(clock)
                intervals = [dict(age_ms=(t-i)*1000, duration_ms=1000, arrivals=800, completions=800)
                             for i in range(t, t-40, -1)]
                waits = [dict(w, waiters=0, mean_wait_us=250) for w in intervals]
                setups = [dict(w, in_flight=48 if not growing and t in (82, 87, 92, 97) else 0,
                               mean_setup_us=15000 if growing and t - w["age_ms"]/1000 > 80 else 5000)
                          for w in intervals]
                return json.dumps([dict(ip="host", ingress_control=dict(state="normal", recent_states=[]),
                                        ingress_groups=dict(multiplexed=0, dedicated=0),
                                        pressure_windows=waits, setup_pressure_windows=setups)])

            clock = iter(range(60, 135))
            with patch.object(mesh, "api", return_value=request), patch.object(bench.time, "sleep"), \
                    patch.object(bench.time, "monotonic", side_effect=range(59, 135)):
                return bench.observe("host", "host", 120, 0, "cold")

        row = observe(False)
        self.assertEqual(row["pending"], {"20": [4.2]*3, "30": [4.2]*2})
        self.assertEqual(max(s[3] for s in row["samples"]), 48)
        with self.assertRaisesRegex(bench.FixedTrialFailed, "4.2 to 12.2"):
            observe(True)

    def test_sustained_lifecycle_rejects_growth_even_with_a_final_drain(self):
        starts = list(range(120))
        samples = [[t, "normal", 0, 0] for t in range(121)]
        for ends, bounded in [(list(range(60, 180)), True),
                              ([60 + t + t // 8 for t in starts], False)]:
            windows = bench.lifecycle_windows(starts, ends, samples, 120, [0]*3)
            self.assertEqual(len(windows), 3)
            self.assertEqual(windows[0]["opened"], 20)
            self.assertEqual(bench.bounded_lifecycle(windows, 3, 1), bounded)
        windows = bench.lifecycle_windows(starts, list(range(60, 180)), samples, 120, [0, 4, 4])
        self.assertTrue(bench.bounded_lifecycle(windows, 3, 1))
        windows[-1]["mean_pending"] += 0.01
        self.assertFalse(bench.bounded_lifecycle(windows, 3, 1))

    def test_pending_growth_depends_on_retirement_in_each_window(self):
        def window(pending, retired=10):
            return dict(mean_live=100, mean_pending=pending, opened=10, retired=retired)

        first = window(20)
        for pending, retired, passed in [(30, 10, True), (30.01, 11, False),
                                         (24, 9, True), (24.01, 9, False)]:
            with self.subTest(pending=pending, retired=retired):
                self.assertEqual(bench.bounded_lifecycle([first, window(25), window(pending, retired)], 3, 10), passed)

    def test_scout_and_retry_use_the_slower_path(self):
        def scout(delivered):
            return dict(drained=True, delivered=True, delivered_rate=delivered)
        paths = {"Same-host": scout(39), "Cross-host": scout(21.9)}
        self.assertEqual(bench.combine(paths, 40, 10, False)["candidate_per_path"], 21)
        def path(opens, retires):
            return {"lifecycle": [dict(opened=o*20, retired=r*20) for o,r in zip(opens, retires)]}
        paths = {"Same-host": path([40]*3, [40]*3), "Cross-host": path([40]*3, [2,20,30])}
        self.assertEqual(bench.retry_rate(paths, 40, False), 18)
        paths["Cross-host"]["lifecycle"].pop()
        self.assertIsNone(bench.retry_rate(paths, 40, False))
        warm = {k: {"warm": {"min_window_rps": r}} for k,r in zip(paths, [70,30])}
        self.assertEqual(bench.retry_rate(warm, 40, True), 27)
        self.assertIsNone(bench.retry_rate(warm, 1, True))

    def test_combined_rate_uses_concurrent_windows_and_both_paths(self):
        common = {"complete": True, "stable": True, "assisted": False, "overflow_only": False, "min_active": 300, "normal": True,
                  "drained": True, "modes": ["normal"], "peak_queue": 0}
        paths = {"Same-host": dict(common, windows=[2, 8, 2]),
                 "Cross-host": dict(common, windows=[8, 2, 8])}
        result = bench.combine(paths, 10, 120, False)
        self.assertEqual((result["rate"], result["cps"]), (20, 10))
        paths["Cross-host"]["stable"] = False
        self.assertFalse(bench.combine(paths, 10, 120, False)["stable"])

    def test_multiplexed_population_is_diagnostic(self):
        common = dict(complete=True, stable=True, normal=False, assisted=False, overflow_only=True,
                      drained=True, modes=["normal"], peak_queue=0, windows=[35]*3, min_active=2100)
        paths = {"Same-host": dict(common), "Cross-host": dict(common)}
        self.assertTrue(bench.combine(paths, 35, 120, False)["overflow_only"])
        paths["Same-host"]["min_active"] += 1
        paths["Cross-host"]["min_active"] -= 1
        result = bench.combine(paths, 35, 120, False)
        self.assertTrue(result["overflow_only"])
        self.assertEqual(result["reference_active_per_path"], 2100)
        self.assertEqual(result["paths"]["Cross-host"]["min_active"], 2099)

    def test_active_floor_detects_a_gap_between_snapshots_on_either_endpoint(self):
        proxy = {"opened": {"a": 1, "b": 79}, "closed": {"a": 80, "b": 121}}
        task = {"opened": {"a": 2, "b": 80.1}, "closed": {"a": 81, "b": 122}}
        self.assertEqual(bench.minimum_active(["a","b"], proxy, task, 60, 120), 0)
        task["opened"]["b"] = 80
        self.assertEqual(bench.minimum_active(["a","b"], proxy, task, 60, 120), 1)

    def test_teardown_requires_each_direction_and_rejects_an_open_session(self):
        rows = [{"direction": kind, "net_id": i+1, "blocked": False, "started_at": 100, "ended_at": 180}
                for i, kind in enumerate(("ingress", "egress", "backend"))]
        with patch.object(mesh, "api", return_value=lambda _: json.dumps({"sessions": rows, "next_before_id": None})):
            self.assertEqual(bench.closed_networks(100), {"ingress": 1, "egress": 1, "backend": 1})
            rows[2]["ended_at"] = None
            with self.assertRaisesRegex(RuntimeError, "backend network"):
                bench.closed_networks(100)
            rows.pop()
            with self.assertRaisesRegex(RuntimeError, "Missing teardown history for backend"):
                bench.closed_networks(100)


if __name__ == "__main__":
    unittest.main()
