import { useState } from 'react'
import { API, fetchJson } from '../../../api/client'
import type { Backend, Build, Node, Topology } from '../../../api/types'
import { WizardProgress } from './WizardProgress'
import { WizardStepDeploy } from './WizardStepDeploy'
import { WizardStepNodes } from './WizardStepNodes'
import { WizardStepReachability } from './WizardStepReachability'
import { WizardStepRoles } from './WizardStepRoles'

const STEPS = ['nodes', 'reachability', 'roles', 'deploy'] as const
type WizardStep = (typeof STEPS)[number]

const STEP_LABELS: Record<WizardStep, string> = {
  nodes: 'Nodes',
  reachability: 'Reachability',
  roles: 'Roles',
  deploy: 'Build & deploy',
}

/** Turns topology creation into a guided four-step flow instead of a bare
 * "name it" form followed by hunting down the Nodes/Build/Deploy controls
 * separately: pick nodes, verify they can reach each other, assign roles,
 * then build & deploy — in that order, since each step depends on the
 * last actually being right (roles need the final node set; deploy needs
 * roles already valid). Every step still just calls the same plain
 * `api::topologies`/`api::nodes` endpoints `TopologyDetailPage` uses too —
 * this is a guided *order* over the existing mutation surface, not a new
 * one of its own (`check-reachability` aside).
 *
 * The `Topology` row itself is created up front, at the end of step 1 —
 * every step after that operates on that one real row, so there's no
 * separate client-only "draft" state to reconcile if the wizard is closed
 * and reopened. Steps 2/3 are otherwise linear with no "back": changing
 * the node selection after nodes are already attached would mean undoing
 * that attachment, which is just what "cancel & discard" already does more
 * simply — restart instead of rewinding. */
export function TopologyWizard({
  nodes,
  backends,
  builds,
  topologies,
  reloadTopologies,
  reloadNodes,
  reloadBuilds,
  onFinish,
  onCancel,
}: {
  nodes: Node[]
  backends: Backend[]
  builds: Build[]
  topologies: Topology[]
  reloadTopologies: () => void
  reloadNodes: () => void
  reloadBuilds: () => void
  onFinish: (topologyId: string) => void
  onCancel: () => void
}) {
  const [step, setStep] = useState<WizardStep>('nodes')
  const [topologyId, setTopologyId] = useState<string | null>(null)
  const [nodeIds, setNodeIds] = useState<string[]>([])
  const [discarding, setDiscarding] = useState(false)

  const selectedNodes = nodes.filter((n) => nodeIds.includes(n.id))
  const topology = topologyId ? (topologies.find((t) => t.id === topologyId) ?? null) : null

  const discard = async () => {
    if (!topologyId) {
      onCancel()
      return
    }
    setDiscarding(true)
    try {
      await fetchJson(`${API.topologies}/${topologyId}`, { method: 'DELETE' })
    } catch {
      // Best-effort: even if this fails (e.g. a deploy is somehow already
      // running), closing the wizard is still safe — the topology is left
      // behind exactly as a normal one, fully editable from its own page.
    } finally {
      setDiscarding(false)
      reloadTopologies()
      reloadNodes()
      onCancel()
    }
  }

  return (
    <div>
      <WizardProgress steps={STEPS} labels={STEP_LABELS} current={step} />

      <div className="mt-5">
        {step === 'nodes' && (
          <WizardStepNodes
            nodes={nodes}
            backends={backends}
            onCreated={(newTopologyId, ids) => {
              setTopologyId(newTopologyId)
              setNodeIds(ids)
              reloadTopologies()
              reloadNodes()
              setStep('reachability')
            }}
          />
        )}

        {step === 'reachability' && <WizardStepReachability nodes={selectedNodes} onNext={() => setStep('roles')} />}

        {step === 'roles' && (
          <WizardStepRoles nodes={selectedNodes} reloadNodes={reloadNodes} onNext={() => setStep('deploy')} />
        )}

        {step === 'deploy' &&
          (topology ? (
            <WizardStepDeploy
              topology={topology}
              builds={builds}
              reloadTopologies={reloadTopologies}
              reloadBuilds={reloadBuilds}
              onFinish={() => onFinish(topology.id)}
            />
          ) : (
            <p className="text-slate-500">loading…</p>
          ))}
      </div>

      {step !== 'deploy' && (
        <div className="mt-5 border-t border-slate-800 pt-4">
          <button
            onClick={discard}
            disabled={discarding}
            className="text-xs text-bad hover:brightness-110 disabled:opacity-50"
          >
            {discarding ? 'discarding…' : topologyId ? 'cancel & discard this topology' : 'cancel'}
          </button>
        </div>
      )}
    </div>
  )
}
