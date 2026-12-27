import type { AgentSession, ProviderModel, ProviderModelOption } from '@waku/client'
import { desktopText, requestText, type DesktopLocale } from './desktop-language'
import type { ModelTrait } from './model-settings'
import { modelAndEffort, selectedTier } from './sidebar-model-detail'
import { effortOptions } from './workspace-keyboard'

type Choice = { label: string; value: string | null; selected: boolean }
type Section = { field: ModelTrait; title: string; choices: Choice[] }
export type ModelTraits = { label: string; fast: boolean; sections: Section[]; hasEffort: boolean }

export function modelTraits(
  locale: DesktopLocale,
  task: AgentSession,
  models: readonly ProviderModel[],
  efforts = effortOptions(locale, task, models),
): ModelTraits | undefined {
  const { model } = modelAndEffort(task, models)
  if (!model) return
  const sections: Section[] = []
  const pendingAuto =
    task.auto_route &&
    !task.provider_cursor &&
    !task.turns.some((turn) => turn.provider_turn_started)
  const reasoning = pendingAuto
    ? []
    : efforts.map((row) =>
        row.value === null ? { ...row, label: desktopText(locale, 'common.default') } : row,
      )
  if (reasoning.length)
    sections.push({
      field: 'reasoning_effort',
      title: desktopText(locale, 'models.reasoning'),
      choices: reasoning,
    })
  function choices(options: readonly ProviderModelOption[], selected: string | undefined) {
    return options.map((option) => ({
      value: option.id,
      label: requestText(locale, option.label_i18n ?? undefined, option.label),
      selected: option.id === selected,
    }))
  }
  const tier = selectedTier(task, model)
  const tiers = choices(model.service_tiers, tier)
  const standard = desktopText(locale, 'models.standard')
  if (tiers.length)
    sections.push({
      field: 'service_tier',
      title: desktopText(locale, 'models.service_tier'),
      choices: [
        { value: 'default', label: standard, selected: tier === 'default' },
        ...tiers.filter((item) => item.value !== 'default'),
      ],
    })
  const window =
    model.context_windows.find((item) => item.id === task.context_window)?.id ??
    model.default_context_window ??
    model.context_windows[0]?.id
  const windows = choices(model.context_windows, window)
  if (windows.length)
    sections.push({
      field: 'context_window',
      title: desktopText(locale, 'models.context_window'),
      choices: windows,
    })
  if (!sections.length) return
  const tierLabel =
    tier === 'default' ? standard : (tiers.find((row) => row.selected)?.label ?? tier)
  const label = reasoning.find((row) => row.selected)?.label ?? tierLabel
  const extra =
    window !== model.default_context_window && windows.find((row) => row.selected)?.label
  return {
    label: extra ? label + ' · ' + extra : label,
    fast: tier === 'fast' || tierLabel.toLowerCase() === 'fast',
    sections,
    hasEffort: efforts.length > 0,
  }
}
