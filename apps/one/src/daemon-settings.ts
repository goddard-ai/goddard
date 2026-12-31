import { settingSource, type MatchSource } from './settings-search'
import { desktopText, type DesktopLocale } from './desktop-language'
import { monitorIcon } from './computer-settings'
import { gitCard, gitFields } from './git-experiments'
import type { WakuClient } from '@waku/client'

const keepAwake = {
  label: 'Keep awake',
  description: 'Stop this machine from sleeping so the mobile and web apps can reach it. On AC power it stays awake even with the lid closed.',
  icon: 'M3 8h14v9a4 4 0 0 1-4 4H7a4 4 0 0 1-4-4zM17 8h2a3 3 0 0 1 0 6h-2M6 2v3m4-3v3m4-3v3',
}

const experiments = {
  subagents_enabled: ['subagents', 'M12 8V4H8M6 8h12a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2v-8a2 2 0 0 1 2-2ZM2 14h2m16 0h2M9 13v2m6-2v2'],
  boss_experiment_enabled: ['boss', 'brain'],
  counsel_experiment_enabled: ['counsel', 'compass'],
  computer_use_experiment_enabled: ['computer_use', monitorIcon],
  integrations_enabled: ['integrations', 'M11 21.73a2 2 0 0 0 2 0l7-4A2 2 0 0 0 21 16V8a2 2 0 0 0-1-1.73l-7-4a2 2 0 0 0-2 0l-7 4A2 2 0 0 0 3 8v8a2 2 0 0 0 1 1.73zM12 22V12m3.3 7 7.703 4.734a2 2 0 0 0 1.994 0L20.7 7m7.5 4.27 9 5.15'],
  wireframes_experiment_enabled: ['wireframes', 'M5 3h14a2 2 0 0 1 2 2v14a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2ZM9 3v18'],
  composer_drafts_experiment_enabled: ['composer_drafts', 'M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8ZM14 2v6h6M8 13h8M8 17h8M8 9h2'],
} as const

type SessionExperiment = keyof typeof experiments
export type DaemonSwitch = SessionExperiment | 'keep_awake'
const sessionFields = Object.keys(experiments) as SessionExperiment[]

export function matchesExperiment(query: string, group: string, card: { label: string; description: string }, locale: DesktopLocale = 'en') {
  const page = desktopText(locale, 'settings.experiments') + ' experiments experimental beta preview unfinished opt in early'
  const text = [page, group, card.label, card.description].join(' ').toLowerCase()
  return query.trim().toLowerCase().split(/\s+/).every((term) => text.includes(term))
}

export function switchCard(field: DaemonSwitch, locale: DesktopLocale) {
  if (field === 'keep_awake') return keepAwake
  const [name, icon] = experiments[field]
  return {
    label: desktopText(locale, `experiments.${name}_title`),
    description: desktopText(locale, `experiments.${name}_description`),
    icon,
  }
}

export function sessionExperiments(query: string, acknowledged: boolean, locale: DesktopLocale = 'en') {
  if (!acknowledged) return []
  const group = desktopText(locale, 'experiments.group_sessions')
  return sessionFields.filter((field) => matchesExperiment(query, group, switchCard(field, locale), locale))
}

export function gitExperiments(query: string, acknowledged: boolean, locale: DesktopLocale = 'en') {
  if (!acknowledged) return []
  const group = desktopText(locale, 'experiments.group_git')
  return gitFields.filter((field) => matchesExperiment(query, group, gitCard(field, locale), locale))
}

export async function daemonSwitch(
  field: DaemonSwitch,
  client: WakuClient,
  enabled?: boolean,
  current: () => boolean = () => true,
) {
  // updateSettings replaces the document. Read it at the time of the
  // gesture so changes made since opening Settings are retained.
  const response = await client.request({ type: 'getSettings' })
  if (response.type !== 'settings' || !current()) throw new Error('Daemon settings unavailable.')
  if (enabled === undefined) return response.settings[field]
  // An old settings file can still have the inner switch on while the
  // experiment is off. Revealing the page must never authorize app control.
  const computer = field === 'computer_use_experiment_enabled'
  if (response.settings[field] === enabled && !(computer && !enabled && response.settings.computer_use_enabled))
    return enabled
  const result = await client.request({
    type: 'updateSettings',
    settings: {
      ...response.settings,
      [field]: enabled,
      ...(computer ? { computer_use_enabled: false } : {}),
    },
  })
  if (result.type !== 'ack' || !current()) throw new Error('Could not update daemon settings.')
  return enabled
}

export function experimentsAcknowledged(saved: string | null, legacy: unknown) {
  return saved === '1' || (!!legacy && typeof legacy === 'object' &&
    'experiments_warning_acknowledged' in legacy && legacy.experiments_warning_acknowledged === true)
}

function settingsMatcher(query: string, source?: MatchSource) {
  const terms = query.trim().toLowerCase().split(/\s+/)
  const page = 'daemon server remote web network expose origin token port websocket'
  return (text: string) =>
    terms.every((term) => text.includes(term) || page.includes(term)) &&
    (!source || settingSource(terms, { label: text }) === source)
}

export type ListenerMode = 'off' | 'unconfirmed' | 'active'

export function listenerMode(
  state: { settings: { enabled: boolean } | null; pending: boolean; uncertain: boolean },
  connected: boolean,
): ListenerMode {
  if (!state.settings?.enabled) return 'off'
  return connected && !state.pending && !state.uncertain ? 'active' : 'unconfirmed'
}

export function listenerRows(query: string, enabled: boolean, confirmed: boolean, source?: MatchSource) {
  const matches = settingsMatcher(query, source)
  return {
    expose: matches(
      'expose managed daemon listen beyond this machine so another goddard client can connect. applies without restarting the daemon.',
    ),
    access:
      enabled &&
      matches(
        'listener access browser origins must match exactly. separate multiple origins with commas.',
      ),
    port:
      enabled &&
      matches(
        'port goddard listens on all network interfaces at this port while exposure is enabled.',
      ),
    origins:
      enabled &&
      matches(
        'allowed browser origins exact http:// or https:// origins allowed to open the websocket.',
      ),
    details:
      enabled &&
      confirmed &&
      matches(
        'connection details enter these in goddard web. the url uses this machine’s local network hostname.',
      ),
    url: enabled && confirmed && matches('websocket url'),
    token: enabled && confirmed && matches('token'),
    qr: enabled && confirmed && matches('qr code'),
  }
}
export type ListenerRows = ReturnType<typeof listenerRows>

export function daemonSections(query: string, external: boolean, source?: MatchSource) {
  const matches = settingsMatcher(query, source)
  return {
    hosts: matches(
      'remote hosts projects tasks connect ssh server websocket running on other machines alongside local ones routes to the daemon that owns it',
    ),
    external:
      external && matches('external daemon managed outside goddard listener browser origins token'),
    awake: matches('keep awake sleep mobile web apps ac power lid closed'),
  }
}

export function buildLabel(version: string | null, commit?: string | null) {
  if (!version) return null
  return commit ? version + ' · ' + commit : version
}

export function debugBuildRows(query: string, app: string | null, daemon: string | null) {
  if (!app) return []
  const terms = query.trim().toLowerCase().split(/\s+/)
  const rows = [
    { name: 'App', value: app },
    { name: 'Daemon', value: daemon ?? 'Disconnected' },
  ]
  return rows.filter((row) =>
    terms.every((term) => ('build commits settings ' + row.name.toLowerCase()).includes(term)),
  )
}

// Keep one host editor mounted even when no rows match. Its React key follows
// the hosts card between direct and inherited results, preserving edits.
export function daemonResults(
  query: string,
  external: boolean,
  exposure: ListenerMode | null,
  builds: ReturnType<typeof debugBuildRows>,
) {
  const groups = (['setting', 'page'] as const).map((source) => {
    const sections = daemonSections(query, external, source)
    const rows = listenerRows(
      query,
      exposure === 'active' || exposure === 'unconfirmed',
      exposure === 'active',
      source,
    )
    const buildRows = source === 'setting' ? builds : []
    const visible =
      buildRows.length > 0 ||
      Object.values(sections).some(Boolean) ||
      (exposure !== null && Object.values(rows).some(Boolean))
    return { source, sections, rows, builds: buildRows, visible }
  })
  const editor =
    groups.find((group) => group.sections.hosts) ??
    groups.find((group) => group.visible) ??
    groups[0]!
  return groups
    .filter((group) => group.visible || group === editor)
    .map((group) => ({
      ...group,
      hostEditor: group === editor,
      key: group === editor ? 'daemon' : 'daemon-' + group.source,
    }))
}

export function reviewBranchCard(locale: DesktopLocale) {
  // The legacy strings still name the old default, but the daemon targets dev.
  return {
    label: desktopText(locale, 'daemon.qa_branch_title'),
    description: desktopText(locale, 'daemon.qa_branch_description').replace(/\bqa\b/, 'dev'),
    placeholder: 'dev',
  }
}

// Keep the last edit even if the user leaves Settings mid-save. Each writer
// belongs to one daemon, and reads its full settings again before each write.
export function reviewBranchWriter(client: WakuClient) {
  let next: string | undefined
  let saving: Promise<string> | undefined
  async function drain() {
    let branch = ''
    while (next !== undefined) {
      branch = next
      next = undefined
      try {
        const response = await client.request({ type: 'getSettings' })
        if (response.type !== 'settings') throw new Error('Daemon settings unavailable.')
        if (next !== undefined || response.settings.qa_branch === branch) continue
        const result = await client.request({
          type: 'updateSettings',
          settings: { ...response.settings, qa_branch: branch },
        })
        if (result.type !== 'ack') throw new Error('Could not save review branch.')
      } catch (error) {
        if (next === undefined) {
          saving = undefined
          throw error
        }
      }
    }
    saving = undefined
    return branch
  }
  return (value: string) => {
    next = value.trim()
    return (saving ??= Promise.resolve().then(drain))
  }
}
