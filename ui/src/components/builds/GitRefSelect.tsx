import { useState } from 'react'
import { API } from '../../api/client'
import type { GitRefs } from '../../api/types'
import { useFetch } from '../../hooks/useFetch'

const CUSTOM = '__custom__'

/** Git-ref picker shared by every "trigger a build" form — lists branches
 * and tags from the configured repo (`GET /api/git-refs`) instead of
 * making the operator remember/type one. Falls back to a free-text input
 * for anything not in that list (a bare commit sha, or the list failing to
 * load at all). */
export function GitRefSelect({
  value,
  onChange,
  disabled,
  className,
}: {
  value: string
  onChange: (value: string) => void
  disabled?: boolean
  className: string
}) {
  const { data: refs, error, loading } = useFetch<GitRefs>(API.gitRefs)
  const hasKnownRefs = (refs?.branches.length ?? 0) > 0 || (refs?.tags.length ?? 0) > 0
  const known = new Set([...(refs?.branches ?? []), ...(refs?.tags ?? [])])
  const [custom, setCustom] = useState(false)

  if (custom || (!loading && !hasKnownRefs)) {
    return (
      <div className="flex items-center gap-1.5">
        <input
          value={value}
          onChange={(e) => onChange(e.target.value)}
          placeholder="main"
          disabled={disabled}
          className={className}
        />
        {hasKnownRefs && (
          <button
            type="button"
            onClick={() => setCustom(false)}
            disabled={disabled}
            className="text-xs text-slate-500 hover:text-slate-300"
          >
            pick…
          </button>
        )}
        {error && <span className="text-xs text-slate-600">(refs failed to load: {error})</span>}
      </div>
    )
  }

  return (
    <select
      value={value}
      disabled={disabled || loading}
      onChange={(e) => {
        if (e.target.value === CUSTOM) {
          setCustom(true)
          onChange('')
        } else {
          onChange(e.target.value)
        }
      }}
      className={className}
    >
      <option value="" disabled>
        {loading ? 'loading refs…' : 'choose a ref…'}
      </option>
      {value && !known.has(value) && <option value={value}>{value}</option>}
      {refs && refs.branches.length > 0 && (
        <optgroup label="branches">
          {refs.branches.map((b) => (
            <option key={b} value={b}>
              {b}
            </option>
          ))}
        </optgroup>
      )}
      {refs && refs.tags.length > 0 && (
        <optgroup label="tags">
          {refs.tags.map((t) => (
            <option key={t} value={t}>
              {t}
            </option>
          ))}
        </optgroup>
      )}
      <option value={CUSTOM}>custom / commit sha…</option>
    </select>
  )
}
