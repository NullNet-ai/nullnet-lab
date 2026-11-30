import { type ReactNode, useState } from 'react'
import { API, fetchJson } from '../../api/client'
import type { BuilderConfig } from '../../api/types'
import { useFetch } from '../../hooks/useFetch'
import { Card } from '../layout/Card'
import { BuilderPicker } from './BuilderPicker'
import { BuilderStatus } from './BuilderStatus'

type Props = {
  /** Called after a successful save — lets the parent refresh anything
   * that depends on which builder is configured (the capability panel). */
  onChange?: () => void
  children?: ReactNode
}

/** Orchestrates the builder-kind picker: loads the persisted choice, saves
 * a new one, and decides whether to show the picker form or the status
 * line. */
export function BuilderConfigPanel({ onChange, children }: Props) {
  const { data: config, error: loadError, reload } = useFetch<BuilderConfig>(API.builderConfig)
  const [editing, setEditing] = useState(false)
  const [saving, setSaving] = useState(false)
  const [saveError, setSaveError] = useState<string | null>(null)

  const save = async (kind: string) => {
    setSaving(true)
    setSaveError(null)
    try {
      await fetchJson(API.builderConfig, {
        method: 'POST',
        headers: { 'content-type': 'application/json' },
        body: JSON.stringify({ kind }),
      })
      setEditing(false)
      reload()
      onChange?.()
    } catch (e) {
      setSaveError(e instanceof Error ? e.message : String(e))
    } finally {
      setSaving(false)
    }
  }

  if (!config) {
    return (
      <Card>
        <p className="text-slate-400">{loadError ?? 'loading…'}</p>
      </Card>
    )
  }

  if (config.kind && children) return <>{children}</>

  return (
    <Card>
      {config.kind === null || editing ? (
        <BuilderPicker
          knownKinds={config.known_kinds}
          initialKind={config.kind}
          saving={saving}
          error={saveError}
          canCancel={config.kind !== null}
          onCancel={() => setEditing(false)}
          onSave={save}
        />
      ) : (
        <BuilderStatus kind={config.kind} onChangeRequested={() => setEditing(true)} />
      )}
    </Card>
  )
}
