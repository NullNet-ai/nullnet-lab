import type { SoftwareGate } from '../../api/types'

export function SoftwareStatus({ gate }: { gate: SoftwareGate | null }) {
  if (!gate) {
    return <p className="text-slate-500">software: no builder configured yet</p>
  }

  return (
    <>
      <p className={gate.ok ? 'text-good' : 'text-warn'}>
        software ({gate.builder}): {gate.ok ? 'ok' : 'LOCKED'}
      </p>
      {!gate.ok && (
        <ul className="list-disc pl-5 text-warn">
          {gate.missing.map((item) => (
            <li key={item}>{item}</li>
          ))}
        </ul>
      )}
    </>
  )
}
