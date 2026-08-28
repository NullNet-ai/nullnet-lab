import type { ReactNode } from 'react'

export type Column<T> = {
  header: string
  render: (row: T) => ReactNode
}

type Props<T> = {
  rows: T[]
  columns: Column<T>[]
  rowKey: (row: T) => string
}

/** A plain column-driven table — every overview section renders its list
 * this way, so the markup lives here once instead of once per resource. */
export function ResourceTable<T>({ rows, columns, rowKey }: Props<T>) {
  return (
    <div className="overflow-x-auto">
      <table className="w-full text-left text-sm">
        <thead className="text-slate-500">
          <tr>
            {columns.map((col) => (
              <th key={col.header} className="border-b border-slate-800 pb-2 pr-4 font-medium">
                {col.header}
              </th>
            ))}
          </tr>
        </thead>
        <tbody>
          {rows.map((row) => (
            <tr key={rowKey(row)} className="border-b border-slate-900">
              {columns.map((col) => (
                <td key={col.header} className="py-2 pr-4 text-slate-300">
                  {col.render(row)}
                </td>
              ))}
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  )
}
