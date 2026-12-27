import type { ProviderKind, ProviderModel } from '@waku/client'
import { desktopText, requestText, type DesktopLocale } from './desktop-language'
import { providers } from './sidebar-model-detail'

// Keep these in sync with the inexpensive commit models in waku-protocol.
const defaults: Partial<Record<ProviderKind, string>> = {
  claude: 'claude-haiku-4-5',
  codex: 'gpt-5.6-luna',
}
export function supportsTitleModel(kind: ProviderKind) {
  return kind !== 'deepSeek' && kind !== 'fx'
}
export function titleModel(kind: ProviderKind, override?: string) {
  return supportsTitleModel(kind) ? (override ?? defaults[kind]) : undefined
}
export function titleModelLabel(
  locale: DesktopLocale,
  kind: ProviderKind,
  models: ProviderModel[],
  override?: string,
) {
  const id = titleModel(kind, override)
  return (
    models.find((model) => model.id === id)?.name ??
    id ??
    desktopText(locale, 'providers.title_model_choose')
  )
}

export function titleChoices(
  locale: DesktopLocale,
  provider: ProviderKind,
  models: ProviderModel[],
  query: string,
) {
  if (!supportsTitleModel(provider)) return []
  const name = providers[provider].name
  const tokens = query.trim().toLowerCase().split(/\s+/)
  const matches = (text: string) => tokens.every((token) => text.toLowerCase().includes(token))
  const choices: {
    key: string
    label: string
    subtitle: string
    target: { provider: ProviderKind; model: string | null }
  }[] = []
  const subtitle = desktopText(
    locale,
    defaults[provider] ? 'providers.title_model_default' : 'providers.title_model_disabled',
  )
  if (matches(name + ' ' + subtitle))
    choices.push({ key: '', label: name, subtitle, target: { provider, model: null } })
  const seen = new Set<string>()
  for (const model of [...models].sort((a, b) =>
    a.name.toLowerCase().localeCompare(b.name.toLowerCase()),
  )) {
    if (!model.id || seen.has(model.id)) continue
    const label = requestText(locale, model.name_i18n ?? undefined, model.name)
    const sub = model.sub_provider?.trim()
    const subtitle = sub && sub.toLowerCase() !== name.toLowerCase() ? sub + ' · ' + name : name
    if (!matches([label, model.name, model.id, subtitle].join(' '))) continue
    seen.add(model.id)
    choices.push({ key: model.id, label, subtitle, target: { provider, model: model.id } })
  }
  return choices
}
