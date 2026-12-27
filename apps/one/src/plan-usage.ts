import type { PlanUsage, ProviderKind, WakuClient } from '@waku/client'
import { proxy, ref } from 'onyxia/valtio'

export const accountLinks: Partial<Record<ProviderKind, string>> = {
  amp: 'https://ampcode.com/settings/usage',
  claude: 'https://claude.ai/settings/usage',
  codex: 'https://chatgpt.com/codex/settings/usage',
  copilot: 'https://github.com/settings/copilot',
  cursor: 'https://cursor.com/dashboard?tab=usage',
  droid: 'https://app.factory.ai/settings/billing',
  kimi: 'https://www.kimi.com/code/console',
  muse: 'https://dev.meta.ai',
}

function createPlanMeter(client: WakuClient, provider: ProviderKind) {
  const fetchable = !!accountLinks[provider] || provider === 'openCode' || provider === 'grok'
  const state = proxy<{ usage: PlanUsage | null; error: string | null; loading: boolean }>({
    usage: null,
    error: null,
    loading: fetchable,
  })
  let pending = false
  let stale = false
  let checked = -Infinity
  let revision = 0

  async function refresh() {
    if (!fetchable || pending || !client.connected) return
    const interval = state.error ? 90000 : stale ? 30000 : provider === 'grok' ? 600000 : 300000
    if (performance.now() - checked < interval) return
    pending = true
    stale = false
    const start = revision
    try {
      const settings = await client.request({ type: 'getSettings' })
      if (settings.type !== 'settings') throw new Error('Could not load provider settings.')
      const result = await client.request({
        type: 'fetchPlanUsage',
        provider,
        binaryOverride: settings.settings.provider_binary_overrides?.[provider] ?? null,
        cliVersion: null,
      })
      if (result.type !== 'planUsage')
        throw new Error('The daemon returned an invalid plan usage response.')
      if (start === revision) state.usage = result.usage ? ref(result.usage) : null
      else if (state.usage && result.usage?.resetCredits && !state.usage.resetCredits)
        state.usage = ref({ ...state.usage, resetCredits: result.usage.resetCredits })
      state.error = null
    } catch (error) {
      if (start === revision)
        state.error = error instanceof Error ? error.message : 'Could not refresh usage.'
    } finally {
      pending = false
      checked = performance.now()
      state.loading = false
    }
  }
  return {
    state,
    refresh,
    invalidate() {
      stale = true
    },
    receive(usage: PlanUsage) {
      revision++
      state.usage = ref({ ...usage, resetCredits: usage.resetCredits ?? state.usage?.resetCredits })
      state.loading = false
      state.error = null
    },
  }
}

// Sessions on different daemon connections can use different provider accounts.
const meters = new WeakMap<WakuClient, Map<ProviderKind, ReturnType<typeof createPlanMeter>>>()
export function planMeter(client: WakuClient, provider: ProviderKind) {
  let providers = meters.get(client)
  if (!providers) meters.set(client, (providers = new Map()))
  let meter = providers.get(provider)
  if (!meter) providers.set(provider, (meter = createPlanMeter(client, provider)))
  return meter
}

export function resetLabel(at: number, now: number) {
  const minutes = Math.ceil((at - now) / 60)
  if (minutes <= 0) return 'Resets soon'
  if (minutes < 60) return `Resets in ${minutes} min`
  if (minutes < 1440)
    return `Resets in ${Math.floor(minutes / 60)} hr` + (minutes % 60 ? ` ${minutes % 60} min` : '')
  const date = new Date(at * 1000)
  const day = ['Sun', 'Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat'][date.getDay()]
  const hour = date.getHours()
  return `Resets ${day} ${hour % 12 || 12}:${String(date.getMinutes()).padStart(2, '0')} ${hour >= 12 ? 'PM' : 'AM'}`
}
