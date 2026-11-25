# Nullnet-Lab

Nullnet-Lab provisions Linux VMs on Proxmox, builds a selected Nullnet revision and deploys it across a topology. It also places application workloads. Each workload stack is a Docker Compose project pinned to a single VM. Use several stacks to distribute services across hosts.

## Run the controller

Set `LAB_ENCRYPTION_KEY` to 32 raw bytes or 64 hex characters and keep it across restarts. The controller uses it to encrypt topology secrets, node SSH keys and backend credentials in SQLite. Start with `cargo run --locked` and open `http://localhost:8085`. Building the controller requires Rust, Node and npm for the embedded UI. Run it on a trusted management network.

| Setting | Default | Purpose |
| --- | --- | --- |
| `DATABASE_URL` | `nullnet-lab.db` | Controller database |
| `NULLNET_REPO_URL` | `https://github.com/NullNet-ai/nullnet.git` | Source repository, also accepts a local checkout path |
| `NULLNET_WORKSPACE_DIR` | `workspace/nullnet` | Disposable builder checkout. The builder force-checks out the selected revision and cleans ignored and untracked files on a cache miss. Give it a dedicated directory. |
| `NULLNET_ARTIFACTS_DIR` | `artifacts` | Release bundles shared by builds of the same commit, compiler and host triple |

The full Docker image includes the local Linux build toolchain. Mount a persistent volume at `/data`. The light image in `Dockerfile.lts` serves the controller without a compiler. Local is the currently implemented builder.

## Deploy a topology

1. Register a Proxmox backend and wait for its golden template. New templates use the Debian 13 generic amd64 kernel, Docker, the Compose plugin and Nullnet client packages. Cloned nodes use DHCP.
2. Create nodes, assign them to a topology and check reachability. Assign exactly one server and one proxy. They may share a node. Every node runs the client.
3. Select a branch, tag or commit and build. The builder runs `cargo xtask build --release` for the client and embedded eBPF, then locked release builds for server and proxy. The artifact includes all three binaries, their systemd units, and the selected revision's client host configuration and runtime helpers.
4. Deploy the build. The controller stages artifacts on every node, installs missing client packages, then activates the server, distributes its CA, starts the proxy and finally starts clients. All roles use the selected build. Redeployment preserves the server database and TLS state. **Wipe database** explicitly resets users and Nullnet configuration.
5. Add Compose YAML in the topology's Stacks panel, pin each stack to its node and apply it. Use the Nullnet admin UI at `https://<server-ip>:8080` to configure service discovery, endpoints and permitted dependencies, or import a Nullnet stack definition there. The Compose file describes what Docker runs. The Nullnet definition describes which services may communicate.

Ordinary redeploys reapply assigned Compose projects and leave unrelated Docker containers and Swarm services running. For a container damaged by an older Nullnet client, use the node's explicit restart action.

## Updating an existing lab

Trigger a fresh build after upgrading from the binaries-only artifact format. Select the resulting build for the topology. Existing templates and VMs retain their OS and kernel. A new backend template uses Debian 13, while redeploy installs missing client tools on existing nodes. Ensure an existing node's kernel supports the networking features of the selected revision.

The upstream `prepare.sh`, `deploy.sh` and `rollback.sh` operate on a source checkout on each host and track backups in `/opt/nullnet`. Lab-managed nodes receive prebuilt artifacts. Their deployment follows the same server/proxy-before-client ordering and uses the controller's build history. Selecting a previous build restores its binaries on redeploy. Restoring a database across incompatible schema changes requires a compatible backup.

The lab sets `IPINFO_DISABLED=true`. Before a benchmark, check the current server invocation's journal for `[geo] enrichment disabled by IPINFO_DISABLED`. Earlier Nullnet revisions may lack that switch.

## Verification

Run `cargo fmt -- --check`, `cargo clippy --locked -- -D warnings` and `cargo test --locked` on Linux. The ignored real-build test takes its source from `NULLNET_REPO_URL` or the sibling `../nullnet` checkout. Manual Proxmox and builder scenarios are under `tests/`.

## Two-node development mesh

In the topology detail page, choose **Install development mesh** after deploying Nullnet with encrypted VXLAN and GeoIP disabled. The installer uses the two assigned nodes, reuses an existing Swarm manager and worker, or initializes a fresh pair with the non-proxy node as manager. A worker already in another Swarm is left in place. Both nodes need Docker and access to the `python:3.13-alpine` image. The server needs its lab bootstrap login to work without MFA. The preset imports its own namespaced stack through the Nullnet API.

The manager hosts web, catalog, inventory, cache and audit. The worker hosts api, orders, search, billing and ledger. Each service has its own Docker network, TLS certificate and backend port. All ten services have HTTPS entry points on proxy ports 20443 through 20452. Use **Add probe ports to topology config** and deploy the configuration before testing. This preserves existing outbound rules and allows the non-proxy node to connect to those listeners.

**Run traffic checks** runs three rounds from each of the two node IPs. For each service, `/health` checks ingress without backend traffic, `/peers` checks all its directed backend dependencies with one-hop HTTPS calls, and `/chain` recursively follows its application dependencies. Every service both sends and receives same-host and cross-host backend requests. A request-scoped failure makes audit return 503 and checks propagation to web as 502. Each of the ten containers also tests egress to a temporary lab-owned responder at `198.18.255.241:18080` on the proxy.

The report checks TLS, HTTP status, identity and trace, matches all 20 ingress client/service combinations to Nullnet sessions using their client and proxy IPs, verifies the backend and egress sessions, and warms the paths with one round, then compares Linux counters across the three measured rounds. The cross-host VXLAN check matches session network IDs to tunnels carrying TX and RX packets at both ends. The ESP check requires matching AES-GCM security associations to advance at the sender and receiver in both directions between the nodes. ESP counters cover the workload as a whole.

For same-host sessions, the lab checks encrypted outgoing packets and decrypted incoming bytes on both MACsec endpoints for the session network ID. The results show separate results for backend, egress and local proxy-to-task ingress. Nullnet versions using a direct local ingress policy redirect can pass all HTTPS probes and fail the ingress MACsec check. A failed encryption check fails the workload.

The preset stack, CA and Swarm services remain available for repeat runs. The most recent operation report is held by the running controller. On Debian lab nodes the per-topology CA and fixture files are under `/root/nullnet-lab-presets/<stack>/`. To retire a preset, remove its namespaced stack on the Swarm manager with `docker stack rm <stack>` and delete the matching stack in the Nullnet configuration UI.

### Component restart checks

**Run traffic checks** restarts the manager's Nullnet client, the worker's Nullnet client, the ingress proxy and the server one at a time on the two assigned lab nodes. Each trial creates active ingress, backend and egress networks and verifies a new systemd invocation for the selected component. It checks ten registrations and unchanged Docker daemon invocations, Swarm task IDs, container IDs, start times and restart counts. Both nodes then repeat HTTPS ingress, backend chains and egress requests on the original containers.

Idle checks inspect session history, endpoint routes, interfaces, MACsec, VXLAN and XFRM on both nodes. Restart trials also compare the warmed idle baseline for iptables and NAT rules, policy routing, Nullnet ipsets, NFQUEUE bindings, traffic-control filters, eBPF object counts and pins, container networking, named namespaces and managed hosts entries. The verifier checks for nonempty per-edge eBPF maps and translated conntrack entries for the retired network IDs. The lab only inspects these resources. Nullnet performs its own cleanup. Restart failures stop subsequent restart trials and appear in the run log.

### Ingress benchmarks

**Run benchmarks** measures same-host ingress (client, proxy and task on the proxy node) and cross-host ingress (client and task on the other node, via the proxy). HTTPS requests use the mesh CA and verify the service identity and request trace. Each trial splits offered requests equally between the two paths and uses web and api as the manager and worker targets. Each probe calls only `/health`. Use the default 60-second timeout on all ten services.

- **Cold networks.** Every request in a trial uses a fresh source IP. A 10-second scout offers up to 256 new IPs/s per path and estimates candidate rates from observed network setups and successful HTTPS deliveries. The search runs at most one midpoint scout and skips candidates within 20% (or one IP/s). A confirmation offers the same rate for 120 seconds total. The first 60 seconds establish cold networks. Seconds 60–120 measure concurrent setup and teardown at the same offered rate. The displayed rate is the lowest completed network cycles/s in three consecutive 20-second windows. The trial must deliver every offered request, drain, and keep setup and network backlog within the reported tolerances. A shared network counts once, even when it serves many fresh IPs.
- **Warm networks.** A trial establishes one client network on each path before timing and sends equal rates of verified HTTPS requests from those same two IPs. A short rate probe selects a candidate for a 120-second confirmation. The displayed rate is the slowest five-second window in that confirmation. All requests must succeed and the session history and both endpoint observers must confirm one network per path.
- **Clean trials.** The controller waits for mesh sessions, ingress groups and pending setup work to drain, and for per-network routes, devices and Nullnet XFRM state and policies to clear on both nodes. Each rate starts from this baseline and can reuse the source range. Traffic checks verify a clean baseline and check closure of ingress, backend and egress sessions after traffic stops. Each clean gate has a 200-second deadline. The congestion controller can retain recovery mode after idle networks have drained. This requires two lab nodes reserved for the workload. The remote generator uses a temporary local route for `198.19.0.0/16`, with a return route on the proxy through the other node. This requires an on-link next hop and a free prefix on both hosts. Same-host clients use loopback addresses.
- **Reading the results.** A completed data-plane cycle requires a stack-scoped ingress session, successful HTTPS, session closure, and installation and removal of its network-ID route at both endpoints. Nullnet's internal ID-pool release acknowledgement is not exposed by the release server API. The results describe tested rates on this mesh and generator. A confirmation at the scout ceiling gives a lower bound on capacity. Cold-normal requires normal control and dedicated ingress throughout the full 120-second trial. For the multiplexed trial the lab temporarily sets max_networks to zero on web and api, verifies multiplexed groups with no dedicated groups on both paths throughout the measurement, and restores the original limits. For a measured rate of R completed cycles/s, the UI shows R × 60 / 2 as a reference population per path alongside the observed minimum. The observed population uses the overlap of route lifetimes at both endpoints and serves as a diagnostic. A regime that the workload cannot sustain stays unconfirmed.

Allow roughly 12–16 minutes for the combined suite when the first candidates hold. Refinement, failed confirmations, and idle recovery can extend the run.
