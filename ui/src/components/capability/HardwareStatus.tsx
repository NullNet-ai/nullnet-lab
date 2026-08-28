import type { HardwareReport } from '../../api/types'

export function HardwareStatus({ report }: { report: HardwareReport }) {
  return (
    <>
      <p className={report.ok ? 'text-emerald-400' : 'text-red-400'}>
        hardware: {report.ok ? 'ok' : 'FAILED'}{' '}
        <span className="text-slate-500">
          ({report.total_ram_gb.toFixed(1)} GB RAM,{' '}
          {report.free_disk_gb.toFixed(1)} GB free disk, {report.cpu_cores} CPU
          core(s))
        </span>
      </p>
      {!report.ok && (
        <ul className="list-disc pl-5 text-red-400">
          {report.reasons.map((reason) => (
            <li key={reason}>{reason}</li>
          ))}
        </ul>
      )}
    </>
  )
}
