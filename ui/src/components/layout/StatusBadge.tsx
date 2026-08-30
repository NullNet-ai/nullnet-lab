// Buckets every BuildStatus/NodeStatus/GoldenTemplateStatus variant from
// src/db/enums.rs, plus every BackendState from src/backend/mod.rs, into
// one of four tones instead of one color per exact string — an
// unrecognized value still renders (as the neutral tone), just without a
// bucket of its own.
const GOOD = new Set(['running', 'success', 'online', 'ready', 'occupied'])
const WARN = new Set(['pending', 'building', 'provisioning', 'deploying', 'misconfigured', 'preparing'])
const BAD = new Set(['failed', 'error', 'authorization_rejected', 'unreachable'])

type Tone = 'good' | 'warn' | 'bad' | 'idle'

function tone(status: string): Tone {
  if (GOOD.has(status)) return 'good'
  if (WARN.has(status)) return 'warn'
  if (BAD.has(status)) return 'bad'
  return 'idle'
}

const PILL_CLASSES: Record<Tone, string> = {
  good: 'bg-good/15 text-good',
  warn: 'bg-warn/15 text-warn',
  bad: 'bg-bad/15 text-bad',
  idle: 'bg-slate-500/15 text-slate-400',
}

const DOT_CLASSES: Record<Tone, string> = {
  good: 'bg-good',
  warn: 'bg-warn motion-safe:animate-pulse',
  bad: 'bg-bad',
  idle: 'bg-slate-400',
}

/** A small state pill — dot + label — used everywhere a resource's status
 * needs to read at a glance (cards, tables, detail-page headers) rather
 * than only as colored text. */
export function StatusBadge({ status }: { status: string }) {
  const t = tone(status)
  return (
    <span
      className={`inline-flex items-center gap-1.5 rounded-full px-2 py-0.5 font-display text-[11px] font-semibold uppercase tracking-wide ${PILL_CLASSES[t]}`}
    >
      <span className={`h-1.5 w-1.5 shrink-0 rounded-full ${DOT_CLASSES[t]}`} />
      {status.replace(/_/g, ' ')}
    </span>
  )
}
