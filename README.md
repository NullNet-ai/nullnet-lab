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
