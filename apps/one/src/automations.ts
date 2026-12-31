import type { Automation, AutomationInput, AutomationRun, AutomationsState, WakuClient } from '@waku/client'
import { desktopText, type DesktopLocale } from './desktop-language'

// A saved host retains its identity across SSH reconnects. Replacing its
// transport gives it a new identity even when the sidebar ID stays the same.
export type AutomationSource = { key: string; identity: object; client: WakuClient }
export type AutomationHost = AutomationSource & {
  connection: object
  state: AutomationsState
}

export type ScheduleRow = { host: AutomationHost; automation: Automation }
export type RunRow = { host: AutomationHost; name: string; run: AutomationRun }

export type AutomationDetail = Pick<AutomationSource, 'key' | 'identity'> & { id: string }

export function automationDetail(host: AutomationHost, id: string): AutomationDetail {
  return { key: host.key, identity: host.identity, id }
}

export function detailOwner(hosts: readonly AutomationHost[], detail: AutomationDetail) {
  return hosts.find(host => host.key === detail.key && host.identity === detail.identity)
}

function ownsConnection(owner: AutomationHost, live: AutomationHost | undefined): live is AutomationHost {
  return !!live && owner.key === live.key && owner.identity === live.identity &&
    owner.client === live.client && owner.connection === live.connection && owner.client.connected
}

// Each broadcast replaces the full document. A delayed read from the same
// connection must not undo a broadcast, even if that read failed.
export function watchAutomations(
  { key, identity, client }: AutomationSource,
  publish: (host: AutomationHost | null) => void,
  failed: () => void,
) {
  let revision = 0
  let connection = {}
  function accept(state: AutomationsState) {
    publish({ key, identity, client, connection, state })
  }
  const stopUpdates = client.subscribeAutomations(state => {
    if (!client.connected) return
    revision++
    accept(state)
  })
  const stopConnection = client.subscribeConnectionState(phase => {
    const read = ++revision
    connection = {}
    publish(null)
    if (phase !== 'connected') return
    void client.request({ type: 'getAutomations' }).then(
      reply => {
        if (revision !== read) return
        if (reply.type === 'automations') accept(reply.state)
        else failed()
      },
      () => {
        if (revision === read) failed()
      },
    )
  })
  return () => {
    revision++
    stopConnection()
    stopUpdates()
  }
}

function compare(a: string, b: string) {
  return a < b ? -1 : a > b ? 1 : 0
}

export function scheduleRows(hosts: readonly AutomationHost[], query: string) {
  const needle = query.trim().toLowerCase()
  const rows: ScheduleRow[] = []
  for (const host of hosts) {
    for (const automation of host.state.automations) {
      if (!needle || [automation.name, automation.prompt, automation.projectPath].some(
        text => text.toLowerCase().includes(needle),
      )) rows.push({ host, automation })
    }
  }
  return rows.sort((a, b) =>
    compare(a.automation.name.toLowerCase(), b.automation.name.toLowerCase()) ||
    compare(a.host.key, b.host.key) || compare(a.automation.id, b.automation.id),
  )
}

export function automationRunRows(hosts: readonly AutomationHost[], query: string, locale: DesktopLocale) {
  const needle = query.trim().toLowerCase()
  const rows: RunRow[] = []
  for (const host of hosts) {
    const names = new Map(host.state.automations.map(a => [a.id, a.name]))
    for (const run of host.state.runs) {
      const name = names.get(run.automationId) ?? desktopText(locale, 'automations.deleted_name')
      if (!needle || name.toLowerCase().includes(needle) || run.error?.toLowerCase().includes(needle))
        rows.push({ host, name, run })
    }
  }
  return rows.sort((a, b) => b.run.scheduledFor - a.run.scheduledFor)
}

// The daemon owns webhook credentials, run history and scheduling timestamps.
export function automationInput(a: Automation, enabled = a.enabled): AutomationInput {
  return {
    id: a.id,
    name: a.name,
    prompt: a.prompt,
    provider: a.provider,
    model: a.model,
    projectPath: a.projectPath,
    workspace: a.workspace,
    baseBranch: a.baseBranch,
    sessionId: a.sessionId,
    schedule: a.schedule,
    webhook: a.webhookSecret !== null,
    timezone: a.timezone,
    enabled,
    precheck: a.precheck,
    missedRunGraceMinutes: a.missedRunGraceMinutes,
    reuseSession: a.reuseSession,
  }
}

export async function changeAutomation(
  row: ScheduleRow,
  action: 'pause' | 'resume' | 'remove' | 'run',
  current: (key: string) => AutomationHost | undefined,
  locale: DesktopLocale,
) {
  const { host, automation } = row
  const { client } = host
  const live = current(host.key)
  if (!ownsConnection(host, live) || !live.state.automations.includes(automation))
    throw new Error(desktopText(locale, 'automations.daemon_unreachable'))
  const automationId = automation.id
  // Never replay a manual run on reconnect. The next document carries its result.
  if (action === 'run') return client.request({ type: 'runAutomationNow', automationId })
  if (action === 'remove') return client.request({ type: 'removeAutomation', automationId })
  return client.request({ type: 'upsertAutomation', input: automationInput(automation, action === 'resume') })
}

export function automationsPreferenceKey(owner: string) {
  return JSON.stringify(['goddard.one.automations.v1', owner])
}

export function automationPreference(saved: string | null, imported: boolean) {
  return saved === '1' || (saved !== '0' && imported)
}

export function nextAutomationRun(a: Automation, now: number, locale: DesktopLocale) {
  if (!a.enabled || a.nextRunAt == null) return '—'
  const seconds = a.nextRunAt - Math.floor(now / 1000)
  if (seconds < 60) return desktopText(locale, 'automations.soon')
  if (seconds < 3600) return desktopText(locale, 'automations.in_minutes', { count: Math.floor(seconds / 60) })
  if (seconds < 86400) return desktopText(locale, 'automations.in_hours', { count: Math.floor(seconds / 3600) })
  return desktopText(locale, 'automations.in_days', { count: Math.floor(seconds / 86400) })
}

// Editing can span unrelated run broadcasts. Accept a new document only when
// the reviewed definition and its connection are still the same.
export async function saveAutomation(
  owner: AutomationHost,
  original: Automation | undefined,
  input: AutomationInput,
  live: AutomationHost | undefined,
  locale: DesktopLocale,
) {
  if (!ownsConnection(owner, live))
    throw new Error(desktopText(locale, 'automations.daemon_unreachable'))
  const latest = live.state.automations.find(a => a.id === input.id)
  if ((original?.id ?? null) !== input.id || (original && (!latest ||
      latest.createdAt !== original.createdAt || latest.webhookSecret !== original.webhookSecret ||
      JSON.stringify(automationInput(latest)) !== JSON.stringify(automationInput(original)))))
    throw new Error(desktopText(locale, 'automations.detail_gone'))
  const reply = await owner.client.request({ type: 'upsertAutomation', input })
  if (reply.type !== 'automation' || (input.id && reply.automation.id !== input.id))
    throw new Error(desktopText(locale, 'automations.daemon_unreachable'))
}
