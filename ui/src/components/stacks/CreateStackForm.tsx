import { useState } from 'react'
import type { Node } from '../../api/types'

type Props = {
  nodes: Node[]
  saving: boolean
  error: string | null
  onCancel: () => void
  onSave: (fields: { name: string; nodeId: string; composeYaml: string }) => void
}

/** Defines a new Stack on this Topology — `nodes` is already filtered to
 * ones assigned to it (see `StacksPanel`). Pinning a node here is optional,
 * same as `AddNodeForm`'s topology picker — a stack can be defined before
 * deciding which node runs it, and pinned/repinned later from the row
 * itself. */
export function CreateStackForm({ nodes, saving, error, onCancel, onSave }: Props) {
  const [name, setName] = useState('')
  const [nodeId, setNodeId] = useState('')
  const [composeYaml, setComposeYaml] = useState('')

  const canSave = name.trim() && !saving

  return (
    <form
      className="space-y-3"
      onSubmit={(e) => {
        e.preventDefault()
        if (canSave) onSave({ name, nodeId, composeYaml })
      }}
    >
      <label className="block">
        <span className="mb-1 block text-sm text-slate-400">name</span>
        <input
          value={name}
          onChange={(e) => setName(e.target.value)}
          placeholder="web"
          className="w-full rounded-lg border border-slate-700 bg-slate-950 px-3 py-2 text-slate-100 placeholder:text-slate-600 focus:border-slate-500 focus:outline-none"
        />
      </label>

      <label className="block">
        <span className="mb-1 block text-sm text-slate-400">
          node <span className="text-slate-600">(optional — pin later)</span>
        </span>
        <select
          value={nodeId}
          onChange={(e) => setNodeId(e.target.value)}
          className="w-full rounded-lg border border-slate-700 bg-slate-950 px-3 py-2 text-slate-100 focus:border-slate-500 focus:outline-none"
        >
          <option value="">— unpinned —</option>
          {nodes.map((node) => (
            <option key={node.id} value={node.id}>
              {node.name}
            </option>
          ))}
        </select>
      </label>

      <label className="block">
        <span className="mb-1 block text-sm text-slate-400">
          docker-compose.yml <span className="text-slate-600">(optional — edit later)</span>
        </span>
        <textarea
          value={composeYaml}
          onChange={(e) => setComposeYaml(e.target.value)}
          rows={8}
          spellCheck={false}
          placeholder={'services:\n  web:\n    image: nginx:latest\n    ports:\n      - "8080:80"\n'}
          className="w-full rounded-lg border border-slate-700 bg-slate-950 p-3 font-mono text-xs text-slate-100 placeholder:text-slate-600 focus:border-slate-500 focus:outline-none"
        />
      </label>

      <div className="flex gap-2 pt-1">
        <button
          type="submit"
          disabled={!canSave}
          className="flex-1 rounded-lg bg-accent px-4 py-2 font-medium text-slate-950 hover:brightness-105 disabled:opacity-50"
        >
          {saving ? 'creating…' : 'create'}
        </button>
        <button
          type="button"
          onClick={onCancel}
          disabled={saving}
          className="rounded-lg border border-slate-700 px-4 py-2 font-medium text-slate-300 hover:border-slate-500 disabled:opacity-50"
        >
          cancel
        </button>
      </div>
      {error && <p className="text-bad">{error}</p>}
    </form>
  )
}
