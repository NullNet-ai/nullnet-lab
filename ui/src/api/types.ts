// Mirrors the `*Response`/`*View` structs serialized by src/api/*.rs.
// Kept as one file since these are plain data shapes with no behavior —
// splitting them per resource would just add indirection for no benefit.

export type BuilderConfig = {
  kind: string | null
  known_kinds: string[]
}

export type HardwareReport = {
  total_ram_gb: number
  free_disk_gb: number
  cpu_cores: number
  ok: boolean
  reasons: string[]
}

export type SoftwareGate = {
  builder: string
  ok: boolean
  missing: string[]
}

export type Capability = {
  hardware: HardwareReport
  software: SoftwareGate | null
}

export type BackendState =
  | 'online'
  | 'offline'
  | 'authorization_rejected'
  | 'misconfigured'
  | 'unreachable'
  | 'error'

export type BackendStatus = {
  state: BackendState
  error: string | null
  cpu: number | null
  mem_used_bytes: number | null
  mem_total_bytes: number | null
  disk_used_bytes: number | null
  disk_total_bytes: number | null
  uptime_secs: number | null
}

export type Backend = {
  id: string
  name: string
  kind: string
  api_url: string
  created_at: number
  updated_at: number
  status: BackendStatus
}

/** Body for `POST /api/backends`. `config` is kind-specific (Proxmox wants
 * `{ node: string }`) — left untyped here for the same reason the backend
 * doesn't fix its shape either: a new backend kind shouldn't need a type
 * change here. */
export type CreateBackendRequest = {
  name: string
  kind: string
  api_url: string
  credential: string
  config: Record<string, unknown>
}

/** `golden_templates` row status — see `db::enums::GoldenTemplateStatus`. */
export type GoldenTemplateStatusValue = 'pending' | 'provisioning' | 'ready' | 'failed'

/** `GET /api/backends/{id}/golden-template` — polled while a backend's
 * golden template is being provisioned in the background. */
export type GoldenTemplate = {
  status: GoldenTemplateStatusValue
  vmid: number | null
  log: string
  error_message: string | null
  updated_at: number
}

/** `topologies.deploy_status` row status — see `db::enums::DeployStatus`.
 * `null` means a deploy has never been triggered for this Topology. */
export type DeployStatusValue = 'deploying' | 'success' | 'failed'

export type Topology = {
  id: string
  name: string
  current_build_id: string | null
  created_at: number
  updated_at: number
  deploy_status: DeployStatusValue | null
  deploy_log: string
  deploy_error: string | null
  deployed_at: number | null
  /** `null` means "use `deploy::env_template`'s default" — see
   * `UpdateTopologyRequest`. */
  net_type: string | null
  ingress_tcp_ports: string | null
  ingress_udp_ports: string | null
  egress_tcp_ports: string | null
  egress_udp_ports: string | null
}

/** Body for `POST /api/topologies`. */
export type CreateTopologyRequest = {
  name: string
}

/** Body for `PATCH /api/topologies/{id}`. Every field optional — omitted
 * means "leave unchanged". */
export type UpdateTopologyRequest = {
  name?: string
  net_type?: string
  ingress_tcp_ports?: string
  ingress_udp_ports?: string
  egress_tcp_ports?: string
  egress_udp_ports?: string
}

/** Body for `POST /api/topologies/{id}/build`. */
export type TriggerBuildRequest = {
  git_ref: string
}

/** Body for `POST /api/builds` — a standalone build, not tied to any
 * Topology at creation (same shape as `TriggerBuildRequest`, just against
 * a route with nothing to point at on success). */
export type CreateBuildRequest = {
  git_ref: string
}

/** Body for `PATCH /api/topologies/{id}/build` — points `current_build_id`
 * at any existing **Success** build, independent of triggering a new one. */
export type SetTopologyBuildRequest = {
  build_id: string
}

/** Body for `POST /api/topologies/{id}/deploy`. `wipe_database` defaults to
 * `false` (preserve) when omitted — nullnet-server's database sits outside
 * the wipe every deploy already does to each node's binaries/services, so
 * it survives a redeploy unless this is explicitly set. */
export type TriggerDeployRequest = {
  wipe_database: boolean
}

/** `GET /api/builds` row — deliberately just enough for a Jenkins-style
 * list (status, ref, commit, age): no log/error text, so the list stays
 * scannable at a glance. See `BuildDetail` for everything else. */
export type Build = {
  id: string
  git_ref: string
  commit_sha: string | null
  status: string
  artifact_path: string | null
  created_at: number
  updated_at: number
}

/** `build_steps` row status — see `db::enums::BuildStepStatus`. Every step
 * of a build's whole pipeline is created `pending` up front, before any of
 * them run — one still `pending` once the build itself is done was never
 * reached at all. */
export type BuildStepStatusValue = 'pending' | 'running' | 'success' | 'failed'

/** One step of a build (clone/fetch, resolve ref, checkout, each cargo
 * command, package) — GitHub-Actions-style, each rendered as its own
 * expandable card carrying its own captured output. `started_at` is only
 * set once a `pending` step actually starts running. */
export type BuildStep = {
  id: string
  seq: number
  name: string
  status: BuildStepStatusValue
  output: string
  started_at: number | null
  finished_at: number | null
}

/** `GET /api/builds/{id}` — a `Build` plus its full step history in
 * execution order, and the build-level failure message (a step failing
 * fails the whole build, but the *build's* own message can add context —
 * e.g. "missing prerequisites" when no step even started). */
export type BuildDetail = Build & {
  error_message: string | null
  steps: BuildStep[]
}

/** `GET /api/git-refs` — a plain `git ls-remote` against the configured
 * repo, no local checkout needed. Backs the git-ref picker in every
 * "trigger a build" form. */
export type GitRefs = {
  branches: string[]
  tags: string[]
}

/** `topology_id` is `null` until assigned — a node is a resource pooled on a
 * backend first, not owned by a Topology from creation. `runs_server`/
 * `runs_proxy` are a *Topology's* decision about this node, not the node's
 * own — always `false` on a freshly created or freshly (re)assigned node,
 * only ever set afterward via `SetNodeRolesRequest`, and reset back to
 * `false` the moment it leaves for a different Topology (or the pool).
 * Independent, not mutually exclusive (a node can run both); every node
 * also always runs nullnet-client, which is universal and isn't its own
 * field. */
export type Node = {
  id: string
  backend_id: string
  topology_id: string | null
  name: string
  runs_server: boolean
  runs_proxy: boolean
  status: string
  remote_ref: string | null
  ip: string | null
  ssh_public_key: string | null
  log: string
  error_message: string | null
  created_at: number
  updated_at: number
}

/** Body for `POST /api/nodes`. `topology_id` is optional — leave it out to add
 * the node to the backend's pool unassigned. Always created role-less — a
 * role is a Topology's decision about one of its own nodes (see
 * `SetNodeRolesRequest`), never a property picked at node-creation time. */
export type CreateNodeRequest = {
  topology_id?: string
  backend_id: string
  name: string
}

/** Body for `POST /api/nodes/{id}/power`. */
export type NodePowerAction = 'start' | 'stop' | 'restart'

/** Body for `PATCH /api/nodes/{id}/topology`. `topology_id: null` unassigns. */
export type AssignNodeRequest = {
  topology_id: string | null
}

/** Body for `PATCH /api/nodes/{id}/roles` — flips `runs_server`/`runs_proxy`
 * on an already-created node. */
export type SetNodeRolesRequest = {
  runs_server: boolean
  runs_proxy: boolean
}

/** Body for `POST /api/nodes/check-reachability`. */
export type CheckReachabilityRequest = {
  node_ids: string[]
}

/** One directed check from `check-reachability` — could `from_node_id`
 * reach `to_node_id`'s IP. `error` is set both for a probe that couldn't
 * even run (no IP/SSH key yet, SSH itself failed) and, with a generic
 * reason, for one that ran and found the connection refused/timed out —
 * `ok` alone is enough to render either as a pass/fail badge. */
export type ReachabilityPair = {
  from_node_id: string
  to_node_id: string
  ok: boolean
  error: string | null
}

export type CheckReachabilityResponse = {
  pairs: ReachabilityPair[]
}

/** `stacks` row status — see `db::enums::StackStatus`. A stack row only
 * ever exists once created (like `Node`/`GoldenTemplate`), so there's no
 * "never applied at all" `null` state the way `Topology.deploy_status`
 * needs — `pending` covers that instead. */
export type StackStatusValue = 'pending' | 'applying' | 'running' | 'failed'

/** One docker-compose stack, owned by a Topology and pinned to at most one
 * of its currently assigned nodes — see `src/db/migrations/
 * 2026-09-01-000018_create_stacks` for why this belongs to the Topology
 * rather than the Node. `node_id` is `null` until pinned. */
export type Stack = {
  id: string
  topology_id: string
  node_id: string | null
  name: string
  compose_yaml: string
  status: StackStatusValue
  log: string
  error_message: string | null
  applied_at: number | null
  created_at: number
  updated_at: number
}

/** Body for `POST /api/stacks`. `node_id` is optional — leave it out to
 * define the stack before deciding which of the topology's nodes runs it. */
export type CreateStackRequest = {
  topology_id: string
  name: string
  compose_yaml?: string
  node_id?: string
}

/** Body for `PATCH /api/stacks/{id}`. Every field optional — omitted means
 * "leave unchanged"; `node_id: null` unpins, `node_id: <id>` pins (moving
 * straight from one pinned node to another is handled in one call). */
export type UpdateStackRequest = {
  compose_yaml?: string
  node_id?: string | null
}

/** `GET /api/nodes/{id}/containers` — every container `docker ps -a` finds
 * on this node, managed by nullnet-lab or not. `managed` is true only when
 * `stack_id` matched one of this node's own pinned Stacks by compose-
 * project label. */
export type ContainerInfo = {
  id: string
  name: string
  image: string
  state: string
  status: string
  stack_id: string | null
  stack_name: string | null
  managed: boolean
}

export type NodeContainersResponse = {
  containers: ContainerInfo[]
}

/** The only three systemd units nullnet-lab ever installs — see
 * `deploy::NULLNET_SERVICES`. Every node always runs `nullnet-client`;
 * `nullnet-proxy`/`nullnet-server` only run where `Node.runs_proxy`/
 * `runs_server` is set. */
export type NullnetService = 'nullnet-server' | 'nullnet-proxy' | 'nullnet-client'

/** `GET /api/nodes/{id}/logs/{service}` — a live `journalctl -u {service}`
 * tail, not persisted or cached (same "what's true right now" reasoning as
 * `NodeContainersResponse`). */
export type NodeLogsResponse = {
  service: string
  log: string
}
