"""Contracts shared by the Swarm preset, Nullnet import and HTTP verifier."""
import asyncio
import ipaddress
import json
import sys
import tempfile
import tomllib
import unittest
from pathlib import Path
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "src" / "deploy"))
import devmesh as mesh
import mesh_benchmark as bench


class DevelopmentMeshTests(unittest.TestCase):
    def setUp(self):
        mesh.stack = "nnlab-example"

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
        self.assertEqual(len(mesh.MANAGER), 5)
        self.assertEqual(set(mesh.PORT.values()), {row["port"] for row in policy})
        for row in policy:
            name = row["name"].split(".")[0]
            spec = services[name]
            self.assertEqual(row["docker_container"], mesh.stack + "_" + name)
            self.assertEqual(row["backends"], list(json.loads(spec["environment"]["PEERS"])))
            self.assertEqual(row["listen_port"], mesh.INGRESS[name])
            for outgoing in [mesh.PEERS[name], [n for n in mesh.ENTRIES if name in mesh.PEERS[n]]]:
                self.assertEqual({peer in mesh.MANAGER for peer in outgoing}, {True, False})
            self.assertEqual(spec["networks"], [name])
            role = "mgr" if name in mesh.MANAGER else "wrk"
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

    def test_macsec_requires_encryption_and_decryption_on_both_endpoints(self):
        before = {"42/c": [1, 17, 88], "42/s": [2, 29, 99]}
        for key, column in [("42/c", 1), ("42/c", 2), ("42/s", 1), ("42/s", 2)]:
            after = {"42/c": [1, 18, 89], "42/s": [2, 30, 100]}
            self.assertEqual(mesh.macsec_pairs(mesh.advancing_links(before, after)), {"42"})
            after[key][column] = before[key][column]
            self.assertFalse(mesh.macsec_pairs(mesh.advancing_links(before, after)))
        self.assertFalse(mesh.macsec_pairs({"42/c", "43/s"}))

    def test_recreated_link_counts_only_packets_on_new_interface(self):
        before = {"42": [10, 100, 200]}
        self.assertEqual(mesh.advancing_links(before, {"42": [11, 1, 1]}), {"42"})
        self.assertFalse(mesh.advancing_links(before, {"42": [11, 0, 1]}))
        self.assertFalse(mesh.advancing_links(before, before))

    def test_esp_requires_same_association_on_sender_and_receiver_in_both_directions(self):
        mgr, worker = "192.0.2.1", "192.0.2.2"
        outbound = f"src {mgr} dst {worker} 1"
        inbound = f"src {worker} dst {mgr} 2"
        with tempfile.TemporaryDirectory() as directory:
            mesh.root = Path(directory)
            samples = {host: [{"esp": {outbound: 3, inbound: 4}}, {"esp": {outbound: 4, inbound: 5}}]
                       for host in (mgr, worker)}
            path = mesh.root / "counter-samples.json"
            path.write_text(json.dumps(samples))
            mesh.encrypted_transport(mgr, worker)
            samples[worker][1]["esp"][inbound] = 4
            samples[worker][1]["esp"][inbound + "9"] = 8
            path.write_text(json.dumps(samples))
            with self.assertRaises(RuntimeError):
                mesh.encrypted_transport(mgr, worker)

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

    def test_shared_network_requires_both_teardowns_and_counts_only_once(self):
        pool = ipaddress.ip_network("127.64.0.0/16")
        mesh.stack = "test"
        samples = [[s, "multiplexing", 0, 0, 1, 0] for s in range(121)]
        samples.append([300, "normal", 0, 0, 0, 0])
        observed = {"since": 100, "samples": samples, "idle": True, "transitions": ["multiplexing"], "normal_in_window": False}
        response = {"sessions": [
            {"peer_ip": str(pool[i+1]), "net_id": 42, "started_at": 101, "ended_at": 399, "blocked": False}
            for i in range(120)], "next_before_id": None}
        load = {"ok": list(range(120)), "errors": [], "missed": 0}
        side = {"opened": {"42": 0.1}, "closed": {"42": 299}}
        with tempfile.TemporaryDirectory() as directory, patch.object(mesh, "api", return_value=lambda _: json.dumps(response)):
            path = Path(directory) / "samples.json"
            path.write_text(json.dumps([load, side, side, observed]))
            row = bench.summarize("api", pool, 1, 120, path)
            self.assertEqual((row["clients"], row["cycles"], row["window_cycles"]), (120, 1, 0))
            self.assertTrue(row["drained"])
            self.assertTrue(row["assisted"])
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
        side = {"opened": dict.fromkeys(ids, 1), "closed": dict(zip(ids, [59, 61, 85, 120, 121]))}
        load = {"ok": list(range(5)), "errors": [], "missed": 0}
        samples = [[s, "normal", 0, 0, 0, 1] for s in range(122)]
        telemetry = {"since": 0, "samples": samples, "transitions": [], "normal_in_window": True, "idle": True}
        rows = [{"peer_ip": str(pool[i+1]), "net_id": net, "started_at": 1, "ended_at": 121,
                 "blocked": False} for i, net in enumerate(ids)]
        with tempfile.TemporaryDirectory() as directory, patch.object(mesh, "api", return_value=lambda _: json.dumps({"sessions": rows, "next_before_id": None})):
            path = Path(directory) / "samples.json"
            path.write_text(json.dumps([load, side, side, telemetry]))
            row = bench.summarize("api", pool, 1, 120, path)
        self.assertEqual((row["seconds"], row["cycles"], row["window_cycles"]), (60, 5, 3))
        self.assertEqual(row["windows"], [0.05, 0.05, 0.05])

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
