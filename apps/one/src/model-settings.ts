import { recordOperation } from './action-journal'
import { sidebarCatalogModel } from './sidebar-model-detail'
import type { CompactTarget } from './compact-context'
import {
  promptConfigurationForSession,
  sameSessionRuntimeOptions,
  type AgentSession,
  type ProviderModel,
  type WakuClient,
} from '@waku/client'

export async function providerCatalog(client: WakuClient, provider: AgentSession['provider']) {
  const settings = await client.request({ type: 'getSettings' })
  if (settings.type !== 'settings') throw new Error('Could not load provider settings.')
  const response = await client.request({
    type: 'probeProvider',
    provider,
    binaryOverride: settings.settings.provider_binary_overrides?.[provider] ?? null,
    discoverModels: true,
    probeVersion: false,
  })
  if (response.type !== 'providerProbe') throw new Error('Could not load models.')
  return response.probe
}

export async function providerModels(client: WakuClient, provider: AgentSession['provider']) {
  return (await providerCatalog(client, provider)).models
}

export function selectedModel(models: ProviderModel[], task: AgentSession) {
  return task.model
    ? sidebarCatalogModel(models, task.model, task.provider)?.model
    : (models.find((item) => item.is_default) ?? models[0])
}

// The daemon may have reassigned a panel session while a picker was open.
export function sameModelOwner(task: AgentSession, session: AgentSession) {
  return (
    session.id === task.id &&
    session.project_id === task.project_id &&
    (session.side_chat_of ?? null) === (task.side_chat_of ?? null) &&
    !!session.incognito === !!task.incognito &&
    !!session.boss_managed === !!task.boss_managed &&
    (session.friend_peer_id ?? null) === (task.friend_peer_id ?? null)
  )
}

export async function saveModelSettings(
  client: WakuClient,
  next: AgentSession,
  previous?: AgentSession,
) {
  const response = await client.request({
    type: 'updateTaskMetadata',
    updates: [
      {
        session_id: next.id,
        edit: {
          type: 'configuration',
          configuration: promptConfigurationForSession(next),
          auto_route: next.auto_route ?? false,
          route_decision: next.route_decision ?? null,
        },
      },
    ],
  })
  if (
    response.type !== 'taskStateSaved' ||
    !response.sessions.some(
      (session) => session.id === next.id && session.project_id === next.project_id,
    )
  )
    throw new Error('The daemon did not save the model settings.')
  if (
    previous?.id === next.id &&
    !previous.incognito &&
    (previous.provider !== next.provider || previous.model !== next.model)
  )
    recordOperation(client, next, 'switch-model')
}

export function effortLocked(status: AgentSession['status']) {
  return ['connecting', 'working', 'waiting', 'background'].includes(status)
}

export type ModelTrait = 'reasoning_effort' | 'service_tier' | 'context_window'

// The configuration RPC writes every model trait. Refresh the owning task
// before changing one field, and never write through a superseded visit.
export async function chooseModelTrait(
  target: CompactTarget,
  field: ModelTrait,
  value: string | null,
) {
  const { client, task, saveModelOptions } = target
  const valid = () => client.connected && target.current()
  if (!saveModelOptions || !valid() || effortLocked(task.status)) return
  let latest = task
  if (!target.draft) {
    const result = await client.request({ type: 'hydrateSession', sessionId: task.id })
    if (!valid()) return
    const session = result.type === 'session' && result.session
    if (
      !session ||
      !sameModelOwner(task, session) ||
      session.archived_at != null ||
      effortLocked(session.status) ||
      !sameSessionRuntimeOptions(task, session)
    )
      throw new Error('Task settings changed. Try choosing the model option again.')
    latest = session
  }
  await saveModelOptions({ ...latest, [field]: value })
}
