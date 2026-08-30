import type { ReactNode } from 'react'

/** The title/subtitle/primary-action row every top-level page opens with. */
export function PageHeader({
  title,
  subtitle,
  action,
}: {
  title: string
  subtitle?: string
  action?: ReactNode
}) {
  return (
    <div className="mb-6 flex items-baseline justify-between gap-4">
      <div>
        <h1 className="font-display text-xl font-bold">{title}</h1>
        {subtitle && <p className="mt-0.5 text-[13px] text-slate-500">{subtitle}</p>}
      </div>
      {action}
    </div>
  )
}
