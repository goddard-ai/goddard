import { recordOperation } from './action-journal'
import {
  promptConfigurationForSession,
  sameSessionRuntimeOptions,
  type AgentSession,
  type WakuClient,
} from '@waku/client'
import { routingReady } from './auto-route'
import { effortLocked } from './model-settings'
import { handoffEnvelope, handoffEvaluation, handoffItems, handoffPlan } from './provider-handoff'
import type { CompactTarget } from './compact-context'

export type SwitchProposal = {
  source: AgentSession
  destination: AgentSession
  turns: number
  returning: boolean
  missing: boolean
  owner: CompactTarget
}

function prior(task: AgentSession, provider: AgentSession['provider']) {
  if (provider === 'antigravity' && !task.antigravity_acp) return
  return task.suspended_provider_sessions?.find(
    (row) => row.provider === provider && row.cursor.provider === provider,
  )
}

export function proposeSwitch(
  owner: CompactTarget,
  source: AgentSession,
  destination: AgentSession,
  missing: boolean,
): SwitchProposal {
  const suspended = prior(source, destination.provider)
  const items = handoffItems(source, suspended?.boundary)
  return {
    owner,
    source,
    destination,
    missing,
    returning: !!suspended,
    turns: new Set(items.map((item) => item.turn)).size,
  }
}

const running = new WeakMap<WakuClient, Set<string>>()

export async function switchProvider(proposal: SwitchProposal) {
  const { owner, source, destination } = proposal
  const { client, cwd } = owner
  const id = source.id
  function check() {
    if (!client.connected || !owner.current()) throw new Error('The selected task changed.')
  }
  check()
  const pending = running.get(client) ?? new Set<string>()
  if (
    pending.has(id) ||
    owner.draft ||
    owner.task.id !== id ||
    destination.id !== id ||
    destination.provider === source.provider
  )
    throw new Error('The task is unavailable for a provider switch.')
  pending.add(id)
  running.set(client, pending)
  try {
    const response = await client.request({ type: 'hydrateSession', sessionId: id }, id)
    check()
    const task = response.type === 'session' && response.session
    if (
      !task ||
      task.id !== id ||
      task.project_id !== source.project_id ||
      task.archived_at != null ||
      task.detail_loaded === false ||
      effortLocked(task.status) ||
      !sameSessionRuntimeOptions(task, source) ||
      (task.history_generation ?? 0) !== (source.history_generation ?? 0) ||
      task.messages.length !== source.messages.length ||
      task.transcript_blocks.length !== source.transcript_blocks.length ||
      JSON.stringify(task.workspace) !== JSON.stringify(source.workspace)
    )
      throw new Error('The task changed. Choose the provider again.')
    const settings = await client.request({ type: 'getSettings' })
    check()
    if (
      settings.type !== 'settings' ||
      settings.settings.disabled_providers.includes(destination.provider)
    )
      throw new Error('The target provider is unavailable.')
    const suspended = prior(task, destination.provider)
    let resume
    if (suspended) {
      const loaded = await client
        .request({ type: 'loadProviderSession', cursor: suspended.cursor, cwd })
        .catch(() => null)
      check()
      if (loaded?.type === 'providerSessionHistory') resume = suspended
    }
    const items = handoffItems(task, resume?.boundary)
    const cli = client.agentCliAvailable
    const plan = handoffPlan(items, !!resume, cli)
    const payload =
      plan.evaluate && routingReady(settings.settings)
        ? handoffEvaluation(items, plan.indexed)
        : undefined
    await client.request({ type: 'indexSession' }, id).catch(() => {})
    check()
    let answers
    if (payload) {
      const result = await client
        .request(
          { type: 'evaluate', ...payload, feature: 'provider-switch', timeoutSecs: 180 },
          undefined,
          id,
          { timeoutMs: 185000 },
        )
        .catch(() => null)
      check()
      if (
        result?.type === 'evaluation' &&
        Object.keys(result.evaluation.answers).length * 2 >= Object.keys(payload.questions).length
      )
        answers = result.evaluation.answers
    }
    const handoff = handoffEnvelope(items, task.provider, !!resume, cli, answers)
    const result = await client.request(
      {
        type: 'switchSessionProvider',
        request: {
          source: task.provider,
          historyGeneration: task.history_generation ?? 0,
          boundary: { messages: task.messages.length, blocks: task.transcript_blocks.length },
          configuration: promptConfigurationForSession(destination),
          resumeCursor: resume?.cursor ?? null,
          handoff,
        },
      },
      id,
    )
    if (
      result.type !== 'session' ||
      result.session?.id !== id ||
      result.session.provider !== destination.provider
    )
      throw new Error('Check the task before attempting another provider switch.')
    if (!task.incognito) recordOperation(client, result.session, 'switch-model')
    return result.session
  } finally {
    pending.delete(id)
  }
}
