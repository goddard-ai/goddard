import type { AgentSession, ProviderAgentPreset } from '@waku/client'
import { desktopText, type DesktopLocale } from './desktop-language'
import { effortLocked } from './model-settings'

export function agentPresetForSession(
  task: AgentSession,
  presets: readonly ProviderAgentPreset[] = [],
) {
  if (task.provider !== 'deepSeek') return null
  return (
    task.agent_preset ?? presets.find((preset) => preset.is_default)?.id ?? presets[0]?.id ?? null
  )
}

function builtin(preset: ProviderAgentPreset) {
  if (preset.is_custom) return
  switch (preset.id) {
    case 'code':
    case 'minimal':
    case 'standard':
      return preset.id
    case 'cordis':
      return 'creator'
  }
}

export function agentPresetMenu(
  locale: DesktopLocale,
  task: AgentSession,
  presets: readonly ProviderAgentPreset[],
) {
  if (
    !presets.length ||
    task.detail_loaded === false ||
    task.provider_cursor ||
    task.messages.length ||
    task.turns.length ||
    effortLocked(task.status)
  )
    return
  const selected = agentPresetForSession(task, presets)
  if (selected === null) return
  const rows = presets.map((preset) => {
    const key = builtin(preset)
    const name = key ? desktopText(locale, `agent_preset.${key}`) : preset.name
    const description = key
      ? desktopText(locale, `agent_preset.${key}_description`)
      : (preset.description ?? desktopText(locale, 'agent_preset.no_description'))
    return {
      id: preset.id,
      selected: preset.id === selected,
      name,
      label: preset.is_custom ? name + ' · ' + desktopText(locale, 'agent_preset.custom') : name,
      description: description.replaceAll('_', '_\u200b'),
    }
  })
  return { label: rows.find((row) => row.selected)?.name ?? selected, rows }
}
