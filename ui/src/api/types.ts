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

export type Backend = {
  id: string
  name: string
  kind: string
  api_url: string
  created_at: number
  updated_at: number
}

export type Entry = {
  id: string
  name: string
  current_build_id: string | null
  created_at: number
  updated_at: number
}

export type Build = {
  id: string
  git_ref: string
  commit_sha: string | null
  status: string
  artifact_path: string | null
  created_at: number
  updated_at: number
  error_message: string | null
}

export type Node = {
  id: string
  backend_id: string
  entry_id: string
  name: string
  role: string
  status: string
  remote_ref: string | null
  ip: string | null
  created_at: number
  updated_at: number
}
