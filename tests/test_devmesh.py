"""Contracts shared by the Swarm preset, Nullnet import and HTTP verifier."""
import json
import sys
import tempfile
import tomllib
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "src" / "deploy"))
import devmesh as mesh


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


if __name__ == "__main__":
    unittest.main()
