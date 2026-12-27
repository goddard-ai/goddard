import { supportsTitleModel } from './title-model'
import {
  readComposerPreferences,
  writeComposerPreferences,
  type AgentSession,
  type DaemonSettings,
  type ProviderKind,
  type WakuClient,
} from '@waku/client'
import { desktopText, type DesktopLocale } from './desktop-language'
import { providerKinds } from './model-discovery'
import { providers } from './sidebar-model-detail'

export const agents: Record<ProviderKind, [string, string]> = {
  antigravity: ['Antigravity CLI', 'agy'],
  amp: ['Amp', 'amp'],
  claude: ['Claude Code', 'claude'],
  codex: ['Codex CLI', 'codex'],
  copilot: ['GitHub Copilot', 'copilot'],
  cursor: ['Cursor CLI', 'cursor-agent'],
  deepSeek: ['DeepSeek Harness', 'dsh'],
  devin: ['Devin CLI', 'devin'],
  droid: ['Droid', 'droid'],
  fx: ['Fx', 'fx'],
  openCode: ['OpenCode', 'opencode'],
  goose: ['Goose', 'goose'],
  grok: ['Grok Build', 'grok'],
  kimi: ['Kimi Code', 'kimi'],
  muse: ['Muse Code', 'muse'],
  ohMyPi: ['Oh My Pi', 'omp'],
  pi: ['Pi', 'pi'],
}
export function codingValues(settings: DaemonSettings) {
  return {
    disabled: settings.disabled_providers ?? [],
    paths: settings.provider_binary_overrides ?? {},
    titles: settings.title_models ?? {},
  }
}
export type CodingValues = ReturnType<typeof codingValues>
export type CodingEdit = { coding: ProviderKind } & (
  { enabled: boolean } | { path: string } | { titleModel: string | null }
)
export function matchingCoding(locale: DesktopLocale, query: string, values?: CodingValues) {
  const tokens = query.trim().toLowerCase().split(/\s+/)
  const group = [
    desktopText(locale, 'settings.providers'),
    desktopText(locale, 'providers.coding_agents'),
    desktopText(locale, 'providers.binary_path'),
  ]
  return providerKinds.filter((kind) => {
    const words = [
      ...group,
      ...agents[kind],
      providers[kind].name,
      values?.paths[kind],
      supportsTitleModel(kind) ? desktopText(locale, 'providers.title_model') : '',
      values?.titles[kind],
      values?.disabled.includes(kind)
        ? desktopText(locale, 'providers.disabled_for_new_tasks')
        : '',
    ]
      .join(' ')
      .toLowerCase()
    return tokens.every((token) => words.includes(token))
  })
}

export async function saveCodingProvider(
  client: WakuClient,
  before: CodingValues,
  edit: CodingEdit,
  current: () => boolean,
) {
  const response = await client.request({ type: 'getSettings' })
  if (response.type !== 'settings' || !current()) throw new Error('Provider settings changed.')
  const settings = { ...response.settings }
  const { disabled, paths, titles } = codingValues(settings)
  const kind = edit.coding
  if ('titleModel' in edit) {
    if (!supportsTitleModel(kind) || edit.titleModel?.trim() === '')
      throw new Error('Unsupported title model.')
    if (titles[kind] !== before.titles[kind]) throw new Error('Title model changed.')
    if ((titles[kind] ?? null) === edit.titleModel) return settings
    const next = { ...titles }
    if (edit.titleModel === null) delete next[kind]
    else next[kind] = edit.titleModel
    settings.title_models = next
  } else if ('path' in edit) {
    if (paths[kind] !== before.paths[kind]) throw new Error('Provider path changed.')
    const path = edit.path.trim()
    if (path === (paths[kind] ?? '')) return settings
    const next = { ...paths }
    if (path) next[kind] = path
    else delete next[kind]
    settings.provider_binary_overrides = next
  } else {
    if (disabled.includes(kind) !== before.disabled.includes(kind))
      throw new Error('Provider status changed.')
    if (disabled.includes(kind) === !edit.enabled) return settings
    settings.disabled_providers = edit.enabled
      ? disabled.filter((p) => p !== kind)
      : [...disabled, kind]
  }
  const result = await client.request({ type: 'updateSettings', settings })
  if (result.type !== 'ack') throw new Error('Provider save failed.')
  return settings
}

export function moveDisabledDrafts(
  drafts: Record<string, AgentSession>,
  disabled: ProviderKind[],
  locked: (id: string) => boolean,
) {
  const provider = providerKinds.find((p) => !disabled.includes(p))
  if (!provider) return drafts
  let next = drafts
  for (const [id, draft] of Object.entries(drafts)) {
    if (!disabled.includes(draft.provider) || locked(id)) continue
    if (next === drafts) next = { ...drafts }
    next[id] = {
      ...draft,
      provider,
      model: null,
      reasoning_effort: null,
      service_tier: null,
      context_window: null,
      agent_preset: null,
      route_decision: null,
    }
  }
  return next
}
export function moveDisabledDefault(
  storage: Parameters<typeof readComposerPreferences>[0],
  owner: string,
  disabled: ProviderKind[],
) {
  const previous = readComposerPreferences(storage, owner)
  const lastProvider = providerKinds.find((p) => !disabled.includes(p))
  if (!lastProvider || !disabled.includes(previous.lastProvider)) return
  writeComposerPreferences(storage, owner, {
    ...previous,
    lastProvider,
    lastModel: null,
    lastReasoningEffort: null,
    lastServiceTier: null,
    lastContextWindow: null,
  })
}
