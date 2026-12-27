import type { AgentSession, WakuClient } from '@waku/client'

export async function startTaskRuntime(
  client: WakuClient,
  task: AgentSession,
  cwd: string,
  assertConnection?: () => void,
  startMode: 'replace' | 'ifAbsent' = 'replace',
) {
  const settings = await client.request({ type: 'getSettings' })
  if (settings.type !== 'settings') throw new Error('Could not load provider settings.')
  const probe = await client.request({
    type: 'probeProvider',
    provider: task.provider,
    binaryOverride: settings.settings.provider_binary_overrides?.[task.provider] ?? null,
    discoverModels: false,
    probeVersion: false,
  })
  if (probe.type !== 'providerProbe' || !probe.probe.installed || !probe.probe.path)
    throw new Error('The selected provider is not installed or could not be found.')
  // Probing a provider can take long enough for the user to revoke access.
  // Never upgrade a disabled start, and recheck both opt-ins on the owning host.
  let computerUseEnabled = false
  if (
    settings.settings.computer_use_enabled === true &&
    settings.settings.computer_use_experiment_enabled === true
  ) {
    assertConnection?.()
    const latest = await client.request({ type: 'getSettings' })
    computerUseEnabled =
      latest.type === 'settings' &&
      latest.settings.computer_use_enabled === true &&
      latest.settings.computer_use_experiment_enabled === true
  }
  const runtimeId = crypto.randomUUID()
  assertConnection?.()
  const started = await client.request(
    {
      type: startMode === 'ifAbsent' ? 'startIfAbsent' : 'start',
      options: {
        provider: task.provider,
        binary: probe.probe.path,
        cwd,
        mode: task.runtime_mode,
        model: task.model ?? null,
        reasoningEffort: task.reasoning_effort ?? null,
        serviceTier: task.service_tier ?? null,
        contextWindow: task.context_window ?? null,
        agentPreset: task.agent_preset ?? null,
        computerUseEnabled,
        readOwnTranscript:
          task.side_chat_of != null ||
          Boolean(task.suspended_provider_sessions?.length) ||
          task.pending_provider_context != null,
        providerCursor: task.provider_cursor as never,
      },
    },
    task.id,
    runtimeId,
  )
  if (started.type !== 'started') throw new Error('The daemon could not start the provider.')
  return runtimeId
}
