import {
  bossRequest,
  type AutoPromptRule,
  type BossIdentity,
  type BossState,
  type DaemonSettings,
  type WakuClient,
} from '@waku/client'
import { proxy, ref } from 'onyxia/valtio'

export const autoPromptPrefix = '[Auto prompt: '

export function autoPromptForContent(content: string, rules: readonly AutoPromptRule[]) {
  if (!content.startsWith(autoPromptPrefix)) return
  const separator = content.indexOf(']\n\n', autoPromptPrefix.length)
  if (separator < 0) return
  const name = content.slice(autoPromptPrefix.length, separator)
  const prompt = content.slice(separator + 3)
  const matches = rules.filter(
    (rule) => rule.enabled && rule.name.replace(/[\r\n]/g, ' ') === name && rule.prompt === prompt,
  )
  return matches.length === 1 ? matches[0] : undefined
}

export function senderIdentities(state: BossState) {
  const identities = new Map<string, BossIdentity>()
  if (state.sessionId) identities.set(state.sessionId, state.identity)
  for (const plan of state.planning ?? []) identities.set(plan.sessionId, state.identity)
  for (const employee of state.retiredEmployees ?? [])
    identities.set(employee.sessionId, employee.identity)
  for (const employee of state.employees) identities.set(employee.sessionId, employee.identity)
  return identities
}

// One observer per transcript, shared by the mounted attribution rows. Never
// load the roster for an ordinary conversation or a prompt rule alone.
export function createMessageSources(client: WakuClient | null) {
  const state = proxy({
    rules: ref([] as AutoPromptRule[]),
    identities: ref(new Map<string, BossIdentity>()),
    saving: null as string | null,
    failed: null as string | null,
  })
  let readers = 0,
    senders = 0,
    generation = 0,
    revision = 0
  let enabled = false
  let timer: ReturnType<typeof setTimeout> | undefined
  let pending = false,
    dirty = false
  let disconnect: (() => void) | undefined
  let rosterVersion = 0
  let lastRead = -Infinity
  let lastRevision: number | undefined
  function clearRoster() {
    rosterVersion++
    lastRead = -Infinity
    lastRevision = undefined
    clearTimeout(timer)
    timer = undefined
    pending = dirty = false
    state.identities = ref(new Map<string, BossIdentity>())
  }
  function roster() {
    if (!client?.connected || !enabled || !senders || timer !== undefined) return
    if (pending) {
      dirty = true
      return
    }
    const request = rosterVersion
    // taskStateChanged includes unrelated streams. Coalesce their broadcasts
    // and cap full Boss document reads while attribution rows stay mounted.
    const delay = Math.max(0, 3000 - (performance.now() - lastRead))
    timer = setTimeout(async () => {
      lastRead = performance.now()
      timer = undefined
      pending = true
      try {
        const result = await bossRequest(client, { type: 'view' })
        if (request !== rosterVersion || result.type !== 'state') return
        if (lastRevision !== undefined && lastRevision === result.state.revision) return
        lastRevision = result.state.revision
        state.identities = ref(senderIdentities(result.state))
      } catch {
        // Keep the ordinary agent label when the roster is unavailable.
      } finally {
        if (request === rosterVersion) {
          pending = false
          if (dirty) {
            dirty = false
            roster()
          }
        }
      }
    }, delay)
  }
  function receive(settings: DaemonSettings) {
    revision++
    state.rules = ref((settings.auto_prompts ?? []).filter((r) => r.enabled))
    enabled = settings.boss_experiment_enabled
    if (enabled) roster()
    else clearRoster()
  }
  function reset() {
    generation++
    enabled = false
    clearRoster()
    state.rules = ref([] as AutoPromptRule[])
    state.saving = state.failed = null
  }
  function observe(sender: boolean) {
    if (!client) return
    readers++
    if (sender) senders++
    if (readers === 1) {
      const settings = client.subscribeSettings(receive)
      const tasks = client.subscribeTaskState(roster)
      const connection = client.subscribeConnectionState((status) => {
        reset()
        if (status !== 'connected') return
        const visit = generation,
          start = revision
        void client
          .request({ type: 'getSettings' })
          .then((reply) => {
            if (visit === generation && start === revision && reply.type === 'settings')
              receive(reply.settings)
          })
          .catch(() => {})
      })
      disconnect = () => {
        settings()
        tasks()
        connection()
      }
    } else if (sender && senders === 1) roster()
    return () => {
      if (sender && --senders === 0) clearRoster()
      if (--readers === 0) {
        disconnect?.()
        disconnect = undefined
        reset()
      }
    }
  }
  async function disable(id: string, content: string) {
    if (!readers || !client?.connected || state.saving) return
    state.saving = id
    state.failed = null
    const visit = generation
    const start = revision
    try {
      // updateSettings replaces the document. Resolve the exact rule again
      // against a fresh copy and abandon the write if a broadcast beat it.
      const reply = await client.request({ type: 'getSettings' })
      if (visit !== generation) return
      if (reply.type !== 'settings' || start !== revision || !client.connected) throw new Error()
      const rules = reply.settings.auto_prompts ?? []
      const rule = autoPromptForContent(content, rules)
      if (!rule || rule.id !== id) {
        receive(reply.settings)
        return
      }
      const settings = {
        ...reply.settings,
        auto_prompts: rules.map((r) => (r === rule ? { ...r, enabled: false } : r)),
      }
      const saved = await client.request({ type: 'updateSettings', settings })
      if (saved.type !== 'ack') throw new Error()
      if (visit === generation && start === revision) receive(settings)
    } catch {
      if (visit === generation) state.failed = id
    } finally {
      if (visit === generation) state.saving = null
    }
  }
  return { state, observe, disable }
}
