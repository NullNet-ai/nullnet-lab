import type { ReactNode } from 'react'
import { useState } from 'react'

type Props = {
  saving: boolean
  error: string | null
  onCancel: () => void
  onSave: (fields: {
    name: string
    apiUrl: string
    node: string
    token: string
    goldenIpCidr: string
    goldenGateway: string
  }) => void
}

/**
 * Registers a Proxmox backend. Only "proxmox" exists today
 * (`backend::KNOWN_KINDS`), so this form is Proxmox-shaped directly rather
 * than a generic kind-picker — revisit (a kind selector switching which
 * fields show, the way `BuilderPicker` switches on `known_kinds`) once a
 * second backend kind actually exists.
 *
 * The golden-template IP/gateway fields are optional here: leaving them
 * blank just means the automatic golden-template job (see
 * `GoldenTemplateStatusCell`) boots the provisioning VM with plain DHCP —
 * same as Proxmox's own cloud-init default. Only fill these in if DHCP
 * doesn't actually work on this backend's network (this lab's own bridge is
 * one such case — see TODO.md).
 */
export function AddBackendForm({ saving, error, onCancel, onSave }: Props) {
  const [name, setName] = useState('')
  const [apiUrl, setApiUrl] = useState('')
  const [node, setNode] = useState('')
  const [token, setToken] = useState('')
  const [goldenIpCidr, setGoldenIpCidr] = useState('')
  const [goldenGateway, setGoldenGateway] = useState('')

  const canSave = name.trim() && apiUrl.trim() && node.trim() && token.trim() && !saving

  return (
    <form
      className="space-y-3"
      onSubmit={(e) => {
        e.preventDefault()
        if (canSave) onSave({ name, apiUrl, node, token, goldenIpCidr, goldenGateway })
      }}
    >
      <p className="text-slate-300">
        Connect a Proxmox VE node. Generate an API token in Proxmox
        (Datacenter → Permissions → API Tokens) and paste it below as{' '}
        <span className="font-mono">user@realm!tokenid=secret</span>.
      </p>

      <Field label="name">
        <input
          value={name}
          onChange={(e) => setName(e.target.value)}
          placeholder="proxmox-lab"
          className={inputClass}
        />
      </Field>
      <Field label="API URL">
        <input
          value={apiUrl}
          onChange={(e) => setApiUrl(e.target.value)}
          placeholder="https://10.0.0.10:8006"
          className={inputClass}
        />
      </Field>
      <Field label="node name">
        <input
          value={node}
          onChange={(e) => setNode(e.target.value)}
          placeholder="proxmox"
          className={inputClass}
        />
      </Field>
      <Field label="API token">
        <input
          value={token}
          onChange={(e) => setToken(e.target.value)}
          placeholder="lab-user@pve!example=xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx"
          className={`${inputClass} font-mono`}
        />
      </Field>

      <p className="pt-1 text-sm text-slate-400">
        A one-time golden template gets built automatically in the background once this
        backend is added — it boots with plain DHCP by default. Only set a static IP/gateway
        here if DHCP doesn't actually work on this network.
      </p>
      <Field label="golden template IP (CIDR)">
        <input
          value={goldenIpCidr}
          onChange={(e) => setGoldenIpCidr(e.target.value)}
          placeholder="10.0.0.50/24"
          className={`${inputClass} font-mono`}
        />
      </Field>
      <Field label="golden template gateway">
        <input
          value={goldenGateway}
          onChange={(e) => setGoldenGateway(e.target.value)}
          placeholder="10.0.0.1"
          className={`${inputClass} font-mono`}
        />
      </Field>

      <div className="flex gap-2 pt-1">
        <button
          type="submit"
          disabled={!canSave}
          className="flex-1 rounded-lg bg-accent px-4 py-2 font-medium text-slate-950 hover:brightness-105 disabled:opacity-50"
        >
          {saving ? 'connecting…' : 'connect'}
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

const inputClass =
  'w-full rounded-lg border border-slate-700 bg-slate-950 px-3 py-2 text-slate-100 placeholder:text-slate-600 focus:border-slate-500 focus:outline-none'

function Field({ label, children }: { label: string; children: ReactNode }) {
  return (
    <label className="block">
      <span className="mb-1 block text-sm text-slate-400">{label}</span>
      {children}
    </label>
  )
}
