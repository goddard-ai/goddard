import { selectedTier } from './sidebar-model-detail'
import { sameSessionRuntimeOptions, type SlashCommand } from '@waku/client'
import { providerModels, selectedModel } from './model-settings'
import { discoverTaskCommands } from './command-submission'
import type { CompactTarget } from './compact-context'

export function fastCommand(command: SlashCommand) {
  return command.name === 'fast' && command.scope === 'Builtin' && command.template == null
}

export async function toggleFast(
  target: CompactTarget,
  current: () => boolean,
  picked?: SlashCommand,
) {
  const { task, client, cwd } = target
  if (task.provider !== 'codex') return false
  function check() {
    if (!current() || !target.current() || !client.connected)
      throw new Error('The task or draft changed. Try again.')
  }
  check()
  const commands = picked ? [picked] : await discoverTaskCommands(client, task, cwd)
  check()
  if (!commands.some(fastCommand)) return false
  const model = selectedModel(await providerModels(client, task.provider), task)
  check()
  const fast = model?.service_tiers.find(
    (tier) => tier.id === 'fast' || tier.id === 'priority' || tier.label.toLowerCase() === 'fast',
  )
  if (!model || !fast) return false
  const tier = selectedTier(task, model) === fast.id ? 'default' : fast.id
  if (!target.saveModelOptions) throw new Error('Model settings are unavailable.')
  if (target.draft) {
    await target.saveModelOptions({ ...task, service_tier: tier })
  } else {
    const result = await client.request({ type: 'hydrateSession', sessionId: task.id })
    check()
    const session = result.type === 'session' && result.session
    if (
      !session ||
      session.id !== task.id ||
      session.project_id !== task.project_id ||
      session.archived_at != null ||
      !sameSessionRuntimeOptions(task, session)
    )
      throw new Error('Task settings changed. Reload the task before changing Fast mode.')
    await target.saveModelOptions({ ...session, service_tier: tier })
  }
  if (target.current())
    target.notify(tier === 'default' ? 'Fast mode disabled' : 'Fast mode enabled')
  return true
}
