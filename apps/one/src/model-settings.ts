import {
  promptConfigurationForSession,
  type AgentSession,
  type ProviderModel,
  type WakuClient,
} from '@waku/client'

export async function providerModels(client: WakuClient, provider: AgentSession['provider']) {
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
  return response.probe.models
}

export function selectedModel(models: ProviderModel[], task: AgentSession) {
  return (
    models.find((item) => item.id === task.model) ??
    (!task.model ? (models.find((item) => item.is_default) ?? models[0]) : undefined)
  )
}

export async function saveModelSettings(client: WakuClient, next: AgentSession) {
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
}
