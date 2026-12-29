import { updateRules, type PromptEdit } from './auto-prompt-rules'
import { inferenceProviders, type InferenceDraft } from './inference-settings'
import type {
  DaemonSettings,
  ProviderKind,
  RouteClassTarget,
  TaskClass,
  WakuClient,
} from '@waku/client'
import { routingReady } from './auto-route'
import { desktopText, type DesktopLocale } from './desktop-language'
import { modelRows, filterModels, type PickerCatalog } from './model-picker'
import type { FavoriteSlot, ModelFavorite } from './model-favorites'
import { providers } from './sidebar-model-detail'

export const backends = {
  typeSafe: inferenceProviders.typeSafe.name,
  vercelGateway: inferenceProviders.vercelGateway.name,
  cloudflare: inferenceProviders.cloudflare.name,
}
export type Backend = keyof typeof backends
export const classes = ['easy', 'medium', 'hard'] as const
export type Rule = { tier: TaskClass; scope?: ProviderKind }
export type JevEdit =
  { promptRule: PromptEdit } | { backend: Backend } | (Rule & { target: RouteClassTarget | null })

function evaluation(provider: Backend, draft?: InferenceDraft) {
  const entry = draft?.field(provider)
  const key = entry?.key?.trim() || null
  const config = entry?.config?.trim() || null
  return {
    provider,
    typesafeApiKey: provider === 'typeSafe' ? key : null,
    vercelApiKey: provider === 'vercelGateway' ? key : null,
    vercelTeamId: provider === 'vercelGateway' ? config : null,
    cloudflareAccountId: provider === 'cloudflare' ? config : null,
    cloudflareApiToken: provider === 'cloudflare' ? key : null,
  }
}

export function jevValues(settings: DaemonSettings) {
  const provider = settings.eval?.provider
  const backend = provider && provider !== 'openRouter' ? provider : 'typeSafe'
  return {
    backend,
    configured: !!settings.eval,
    ready: routingReady({ ...settings, eval: evaluation(backend) }),
    prompts: settings.auto_prompts ?? [],
    global: settings.route_classes ?? {},
    local: settings.provider_route_classes ?? {},
  }
}
export type JevValues = ReturnType<typeof jevValues>
export function routeEntry(values: JevValues, { tier, scope }: Rule) {
  return (scope ? values.local[scope] : values.global)?.[tier]
}
export function routeId(target?: RouteClassTarget | null) {
  return target
    ? JSON.stringify([target.provider, target.model ?? null, target.effort ?? null])
    : 'none'
}

export async function saveJev(
  client: WakuClient,
  previous: JevValues,
  edit: JevEdit,
  current: () => boolean,
) {
  const result = await client.request({ type: 'getSettings' })
  if (result.type !== 'settings' || !current() || !client.connected)
    throw new Error('Daemon settings changed.')
  const settings = { ...result.settings }
  const latest = jevValues(settings)
  if ('promptRule' in edit) {
    settings.auto_prompts = updateRules(latest.prompts, edit.promptRule)
  } else if ('backend' in edit) {
    if (latest.backend !== previous.backend || latest.configured !== previous.configured)
      throw new Error('The evaluation provider changed.')
    settings.eval = evaluation(edit.backend)
  } else {
    const { scope, tier, target } = edit
    if (routeId(routeEntry(latest, edit)) !== routeId(routeEntry(previous, edit)))
      throw new Error('The routing rule changed.')
    if (
      target &&
      ((scope && scope !== target.provider) ||
        settings.disabled_providers.includes(target.provider))
    )
      throw new Error('Provider unavailable.')
    const rules = { ...(scope ? latest.local[scope] : latest.global) }
    if (target)
      rules[tier] = {
        provider: target.provider,
        model: target.model ?? null,
        effort: target.effort ?? null,
      }
    else delete rules[tier]
    if (scope) {
      const local = { ...latest.local }
      if (Object.keys(rules).length) local[scope] = rules
      else delete local[scope]
      settings.provider_route_classes = local
    } else settings.route_classes = rules
  }
  const response = await client.request({ type: 'updateSettings', settings })
  if (response.type !== 'ack') throw new Error('Could not save Jev settings.')
  return jevValues(settings)
}

export async function testJev(client: WakuClient, provider: Backend, draft?: InferenceDraft) {
  const reply = await client.request({
    type: 'testEvalConnection',
    settings: evaluation(provider, draft),
  })
  if (reply.type !== 'evaluation') throw new Error('Unexpected response.')
  return { model: reply.evaluation.model, latency: reply.evaluation.latencyMs }
}

export function jevMatches(locale: DesktopLocale, query: string) {
  const terms = [
    desktopText(locale, 'settings.jev'),
    desktopText(locale, 'settings.jev_keywords'),
    desktopText(locale, 'jev.auto_model_routing'),
    desktopText(locale, 'jev.title_rewrites_title'),
    desktopText(locale, 'jev.title_rewrites_description'),
    desktopText(locale, 'routing.backend'),
    desktopText(locale, 'routing.credential'),
    desktopText(locale, 'routing.provider_classes'),
    ...classes.map((t) => desktopText(locale, `routing.class_${t}`)),
    ...Object.values(backends),
  ]
    .join(' ')
    .toLowerCase()
  return query
    .toLowerCase()
    .trim()
    .split(/\s+/)
    .every((term) => terms.includes(term))
}

export type RouteChoice = {
  key: string
  label: string
  subtitle: string
  target: RouteClassTarget | null
}
export function routeChoices(
  locale: DesktopLocale,
  catalog: PickerCatalog,
  slots: FavoriteSlot[],
  recent: ModelFavorite[],
  query: string,
  scope?: ProviderKind,
) {
  const choices: RouteChoice[] = []
  const seen = new Set<string>()
  function add(target: RouteClassTarget | null, label: string, subtitle: string) {
    const key = routeId(target)
    if (!seen.has(key)) choices.push({ key, target, label, subtitle })
    seen.add(key)
  }
  const matches = (text: string) =>
    query
      .trim()
      .toLowerCase()
      .split(/\s+/)
      .every((term) => text.toLowerCase().includes(term))
  const none = desktopText(locale, 'routing.no_override')
  if (matches(none)) add(null, none, desktopText(locale, 'routing.no_override_description'))
  const rows = filterModels(modelRows(locale, null, catalog, slots, recent), query)
  const combo = (row: (typeof rows)[number]) => {
    const { provider, model, effort } = row.combo
    if (scope && provider !== scope) return
    add(
      { provider, model, effort },
      [row.label, row.detail].filter(Boolean).join(' · '),
      row.subtitle,
    )
  }
  for (const row of rows) if (row.section === 'favorites' || row.section === 'recent') combo(row)
  for (const provider of Object.keys(providers) as ProviderKind[]) {
    if (!catalog.has(provider) || (scope && scope !== provider)) continue
    const name = providers[provider].name
    const label = desktopText(locale, 'routing.provider_default')
    if (matches(name + ' ' + label + ' provider:' + provider)) add({ provider }, label, name)
    for (const row of rows) if (row.combo.provider === provider) combo(row)
  }
  return choices
}

export const jevTabs = ['suggestions', 'automation', 'usage'] as const
type JevTab = (typeof jevTabs)[number]

// A suggested action can also have a threshold on Automation. Keep its
// destination independent of translated titles and the filtered row order.
export function jevTabLink(select: (tab: JevTab) => void, tab: JevTab) {
  return (row: string) => ({
    target: tab + '/' + row,
    onVisit: () => select(tab),
  })
}

export function routingTarget(scope: ProviderKind | undefined, tier: TaskClass) {
  return 'routing/' + (scope ?? 'global') + '/' + tier
}
