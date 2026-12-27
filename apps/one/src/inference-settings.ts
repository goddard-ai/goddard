import type { DaemonSettings, InferenceProvider, WakuClient } from '@waku/client'
import { desktopText, type DesktopLocale } from './desktop-language'

export const inferenceProviders = {
  typeSafe: {
    name: 'TypeSafe',
    icon: 'provider-typesafe',
    url: 'https://typesafe.ai',
    contexts: ['eval'],
    placeholder: 'routing.typesafe_key_placeholder',
  },
  vercelGateway: {
    name: 'Vercel AI Gateway',
    icon: 'integration-vercel',
    url: 'https://vercel.com/docs/ai-gateway',
    contexts: ['eval', 'text', 'speech'],
    placeholder: 'routing.vercel_key_placeholder',
  },
  cloudflare: {
    name: 'Cloudflare Workers AI',
    icon: 'provider-cloudflare',
    url: 'https://developers.cloudflare.com/workers-ai/get-started/rest-api/',
    contexts: ['eval', 'text'],
    placeholder: 'routing.cloudflare_token_placeholder',
  },
  openRouter: {
    name: 'OpenRouter',
    icon: 'provider-openrouter',
    url: 'https://openrouter.ai/settings/keys',
    contexts: ['text', 'speech'],
    placeholder: 'inference.openrouter_key_placeholder',
  },
} as const
export const inferenceKinds = Object.keys(inferenceProviders) as InferenceProvider[]
export function configField(kind: InferenceProvider) {
  if (kind === 'vercelGateway') return 'team_id'
  if (kind === 'cloudflare') return 'account_id'
}

type Status = { stored: boolean; config: string; ready: boolean }
export type InferenceValues = Record<InferenceProvider, Status>
export function inferenceValues(settings: DaemonSettings): InferenceValues {
  const values = {} as InferenceValues
  for (const kind of inferenceKinds) {
    const entry = settings.inference?.[kind]
    const field = configField(kind)
    const config = field ? (entry?.config?.[field] ?? '') : ''
    const stored = entry?.credentialConfigured === true
    values[kind] = { stored, config, ready: stored && (kind !== 'cloudflare' || !!config.trim()) }
  }
  return values
}

export function matchingInference(locale: DesktopLocale, query: string) {
  const group = [
    desktopText(locale, 'settings.providers'),
    desktopText(locale, 'inference.providers'),
    desktopText(locale, 'inference.api_key'),
  ]
  const tokens = query.toLowerCase().trim().split(/\s+/)
  return inferenceKinds.filter((kind) => {
    const spec = inferenceProviders[kind]
    const words = [
      ...group,
      spec.name,
      kind,
      ...spec.contexts.map((c) => desktopText(locale, `inference.context_${c}`)),
    ]
    if (kind === 'cloudflare') words.push(desktopText(locale, 'routing.cloudflare_account'))
    if (kind === 'vercelGateway') words.push(desktopText(locale, 'routing.vercel_team'))
    const text = words.join(' ').toLowerCase()
    return tokens.every((token) => text.includes(token))
  })
}

type Input = { key?: string; config?: string; initial: Status }
// Keep pending keys out of the settings snapshot, persistent preferences and error text.
export function inferenceDraft() {
  const fields = new Map<InferenceProvider, Input>()
  return {
    field(kind: InferenceProvider) {
      return fields.get(kind)
    },
    edit(kind: InferenceProvider, field: 'key' | 'config', text: string, status: Status) {
      const entry = fields.get(kind) ?? { initial: status }
      entry[field] = text
      if (
        !entry.key?.trim() &&
        (entry.config === undefined || entry.config.trim() === status.config)
      )
        fields.delete(kind)
      else fields.set(kind, entry)
    },
    dirty() {
      return fields.size > 0
    },
    clear() {
      fields.clear()
    },
    removed(kind: InferenceProvider) {
      const entry = fields.get(kind)
      if (entry) entry.initial = { ...entry.initial, stored: false, ready: false }
    },
  }
}
export type InferenceDraft = ReturnType<typeof inferenceDraft>
export type InferenceEdit = { draft: InferenceDraft; remove?: InferenceProvider }

export async function saveInference(
  client: WakuClient,
  previous: InferenceValues,
  { draft, remove }: InferenceEdit,
  current: () => boolean,
) {
  if (!remove && !draft.dirty()) return
  const result = await client.request({ type: 'getSettings' })
  if (result.type !== 'settings' || !client.connected || !current())
    throw new Error('The settings changed.')
  const values = inferenceValues(result.settings)
  const inference = { ...result.settings.inference }
  for (const kind of inferenceKinds) {
    const entry = draft.field(kind)
    if (remove ? kind !== remove : !entry) continue
    const baseline = remove ? previous[kind] : entry!.initial
    if (values[kind].stored !== baseline.stored || values[kind].config !== baseline.config)
      throw new Error('The provider settings changed.')
    const prior = inference[kind]
    const config = { ...prior?.config }
    const field = configField(kind)
    if (!remove && field && entry?.config !== undefined) {
      const text = entry.config.trim()
      if (text) config[field] = text
      else delete config[field]
    }
    inference[kind] = {
      credentialConfigured: values[kind].stored,
      config,
      apiKey: remove ? '' : entry?.key?.trim() || null,
    }
  }
  const ack = await client.request({
    type: 'updateSettings',
    settings: { ...result.settings, inference },
  })
  if (ack.type !== 'ack') throw new Error('The daemon did not confirm the change.')
  if (remove) draft.removed(remove)
  else draft.clear()
}
