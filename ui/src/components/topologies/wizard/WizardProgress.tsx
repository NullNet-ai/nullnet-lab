/** Step indicator strip shared by every step of `TopologyWizard` — a plain
 * numbered/checked pill per step plus its label, generic over the step-key
 * union so it isn't tied to this one wizard's four steps specifically. */
export function WizardProgress<T extends string>({
  steps,
  labels,
  current,
}: {
  steps: readonly T[]
  labels: Record<T, string>
  current: T
}) {
  const currentIndex = steps.indexOf(current)
  return (
    <div className="flex flex-wrap items-center gap-2 text-xs">
      {steps.map((step, i) => {
        const done = i < currentIndex
        const active = step === current
        return (
          <div key={step} className="flex items-center gap-2">
            <span
              className={`flex h-6 w-6 shrink-0 items-center justify-center rounded-full font-display font-semibold ${
                active ? 'bg-accent text-slate-950' : done ? 'bg-good/20 text-good' : 'bg-slate-800 text-slate-500'
              }`}
            >
              {done ? '✓' : i + 1}
            </span>
            <span className={active ? 'font-semibold text-slate-200' : 'text-slate-500'}>{labels[step]}</span>
            {i < steps.length - 1 && <span className="mx-1 h-px w-6 bg-slate-700" />}
          </div>
        )
      })}
    </div>
  )
}
