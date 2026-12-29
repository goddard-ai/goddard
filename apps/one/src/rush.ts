import { resumeRush, type RushRuntime } from './rush-resume'
import { sameSessionRuntimeOptions, type AgentSession, type WakuClient } from '@waku/client'
import { saveModelSettings, selectedModel } from './model-settings'
import { selectedTier, sidebarProviderModels } from './sidebar-model-detail'
import { sidebarTaskTimestamp } from './sidebar-tasks'

// Partition before pin, dormancy and history limits. Keep the original task
// metadata so switching Rush off restores its usual placement.
export function partitionRush(
  visible: AgentSession[],
  rushed: ReadonlySet<string>,
  ordering: 'last_updated' | 'last_created',
) {
  const priority: AgentSession[] = []
  const regular: AgentSession[] = []
  for (const task of visible) (rushed.has(task.id) ? priority : regular).push(task)
  priority.sort((a, b) => sidebarTaskTimestamp(b, ordering) - sidebarTaskTimestamp(a, ordering))
  return { priority, regular }
}

// Rush is window-local. Only the supported tier change is durable.
export async function promoteRush(
  client: WakuClient,
  task: AgentSession,
  current: () => boolean,
  runtime?: RushRuntime,
) {
  const valid = () => client.connected && current()
  if (!valid() || task.service_tier === 'fast') return
  const models = await sidebarProviderModels(client, task.provider, valid)
  if (!valid()) return
  const model = selectedModel(models, task)
  if (
    !model?.service_tiers.some((tier) => tier.id === 'fast') ||
    selectedTier(task, model) === 'fast'
  )
    return
  const response = await client.request({ type: 'hydrateSession', sessionId: task.id })
  if (!valid()) return
  const latest = response.type === 'session' && response.session
  if (
    !latest ||
    latest.id !== task.id ||
    latest.project_id !== task.project_id ||
    latest.archived_at != null ||
    !!latest.incognito !== !!task.incognito ||
    (latest.history_generation ?? 0) !== (task.history_generation ?? 0) ||
    !sameSessionRuntimeOptions(task, latest)
  )
    return
  const promoted = { ...latest, service_tier: 'fast' }
  await saveModelSettings(client, promoted, latest)
  if (runtime && valid()) await resumeRush(client, promoted, runtime, valid)
  return true
}
