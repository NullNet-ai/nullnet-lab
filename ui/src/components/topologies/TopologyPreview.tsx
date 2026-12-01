import { useEffect, useId, useRef, useState } from 'react'
import { edgePath, egressEdgePath, layoutNodes, longEdgePath, NODE_H, NODE_W, svgDims, type TopoEdge } from './graphLayout'

type Service = { id: string; registered: boolean; active_replica_count: number; replica_count: number }
export type StackGraph = { nodes: Service[]; edges: TopoEdge[]; proxies: string[] }

const colors = { ingress: '#70b7ff', backend: '#81dbaa', egress: '#f5b878' }

function Graph({ graph }: { graph: StackGraph }) {
  const marker = useId()
  const viewport = useRef<HTMLDivElement>(null)
  const drag = useRef<{ id: number; originX: number; originY: number } | null>(null)
  const [pan, setPan] = useState({ x: 0, y: 0 })
  const [zoom, setZoom] = useState(1)
  const clamp = (value: number) => Math.min(8, Math.max(0.5, value))

  useEffect(() => {
    const element = viewport.current
    if (!element) return
    const wheel = (event: WheelEvent) => {
      event.preventDefault()
      setZoom(value => clamp(value * (event.deltaY < 0 ? 1.12 : 1 / 1.12)))
    }
    element.addEventListener('wheel', wheel, { passive: false })
    return () => element.removeEventListener('wheel', wheel)
  }, [])

  const proxies = new Set(graph.proxies)
  for (const edge of graph.edges) {
    if (edge.kind === 'ingress') proxies.add(edge.from)
    if (edge.kind === 'egress') proxies.add(edge.to)
  }
  const nodes = [
    ...[...proxies].sort().map(id => ({ id, kind: 'proxy' as const })),
    ...graph.nodes.map(service => ({ ...service, kind: 'service' as const })),
  ]
  const { pos, waypoints } = layoutNodes(nodes, graph.edges)
  const { w, h } = svgDims(pos)
  return <div className="relative h-full">
    <div ref={viewport} className="h-full touch-none cursor-grab select-none overflow-hidden rounded bg-slate-950 active:cursor-grabbing"
      onPointerDown={event => {
        if (!event.isPrimary || event.button !== 0 || drag.current) return
        event.currentTarget.setPointerCapture(event.pointerId)
        drag.current = { id: event.pointerId, originX: event.clientX - pan.x, originY: event.clientY - pan.y }
      }}
      onPointerMove={event => {
        const start = drag.current
        if (start?.id === event.pointerId) {
          setPan({ x: event.clientX - start.originX, y: event.clientY - start.originY })
        }
      }}
      onLostPointerCapture={event => {
        if (drag.current?.id === event.pointerId) drag.current = null
      }}>
      <svg role="img" aria-label="Live service and proxy connections" viewBox={`0 0 ${w + 60} ${h}`}
        className="h-full w-full" style={{ transform: `translate(${pan.x}px, ${pan.y}px) scale(${zoom})` }}>
        <defs>{Object.entries(colors).map(([kind, color]) =>
          <marker key={kind} id={marker + kind} viewBox="0 0 8 8" refX="8" refY="4" markerWidth="6" markerHeight="6" orient="auto">
            <path d="M0 0 L8 4 L0 8Z" fill={color}/></marker>)}</defs>
        {graph.edges.map(edge => {
          const from = pos.get(edge.from), to = pos.get(edge.to)
          if (!from || !to) return null
          const key = edge.from + '\0' + edge.to
          const via = waypoints.get(key)
          const d = via?.length ? longEdgePath(from, via, to)
            : edge.kind === 'egress' ? egressEdgePath(from, to) : edgePath(from, to)
          return <path key={key + edge.kind} d={d} fill="none" stroke={colors[edge.kind]} strokeWidth="2"
            markerEnd={`url(#${marker + edge.kind})`}><title>{edge.from} → {edge.to} · {edge.count} {edge.kind} connections</title></path>
        })}
        {nodes.map(node => {
          const { x, y } = pos.get(node.id)!
          const proxy = node.kind === 'proxy'
          return <g key={node.id} transform={`translate(${x} ${y})`}>
            <title>{node.id}</title>
            <rect width={NODE_W} height={NODE_H} rx="7" fill="#121d2e" stroke={proxy ? colors.ingress : node.registered ? colors.backend : '#e1594f'} strokeDasharray={proxy ? '5 3' : undefined}/>
            <text x={NODE_W/2} y="21" textAnchor="middle" fill="#edf2fa" fontSize="14">{proxy ? 'Proxy' : node.id.split('.nnlab-')[0]}</text>
            <text x={NODE_W/2} y="39" textAnchor="middle" fill="#a5b4ca" fontSize="11">{proxy ? node.id : `${node.active_replica_count} active / ${node.replica_count} replicas`}</text>
          </g>
        })}
      </svg>
    </div>
    <div className="absolute right-2 bottom-2 flex gap-1 rounded border border-slate-700 bg-slate-900 px-1 text-sm">
      <button className="px-2 py-1" aria-label="Zoom out" onClick={() => setZoom(clamp(zoom / 1.4))}>−</button>
      <button className="px-2" aria-label="Fit graph" onClick={() => { setZoom(1); setPan({ x: 0, y: 0 }) }}>Fit</button>
      <button className="px-2" aria-label="Zoom in" onClick={() => setZoom(clamp(zoom * 1.4))}>+</button>
    </div>
  </div>
}

export function TopologyPreview({ graph, running, idle = false }: { graph?: StackGraph; running: boolean; idle?: boolean }) {
  const dialog = useRef<HTMLDialogElement>(null)
  const content = graph && (graph.nodes.length || graph.proxies.length) ? <Graph graph={graph}/>
    : <p className="grid h-full place-items-center text-sm text-slate-400">{idle ? 'Start checks or benchmarks to see the running topology.' : running ? 'Waiting for the stack graph…' : 'No graph snapshot available.'}</p>
  const title = idle ? 'Topology preview' : running ? 'Live topology' : 'Last topology snapshot'
  return <section className="rounded-lg border border-slate-700 bg-slate-900 p-3">
    <header className="mb-2 flex items-center justify-between"><h2 className="font-semibold">{title}</h2>
      <button className="text-sm underline" onClick={() => dialog.current?.showModal()}>Expand</button></header>
    <div className="h-64">{content}</div>
    <dialog ref={dialog} aria-label={title} className="fixed inset-0 m-auto h-[90dvh] w-[96vw] max-w-none rounded-lg border border-slate-700 bg-slate-900 p-4 text-slate-100 backdrop:bg-black/70">
      <div className="flex h-full flex-col"><header className="mb-2 flex justify-between"><strong>{title}</strong>
        <button className="text-sm underline" onClick={() => dialog.current?.close()}>Close</button></header>
        <div className="min-h-0 flex-1">{content}</div></div>
    </dialog>
  </section>
}
