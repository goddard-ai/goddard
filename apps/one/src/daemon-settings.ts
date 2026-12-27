import type { WakuClient } from '@waku/client'

export type DaemonSwitch = 'keep_awake' | 'composer_drafts_experiment_enabled'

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
  if (enabled === undefined || response.settings[field] === enabled)
    return response.settings[field]
  const result = await client.request({
    type: 'updateSettings',
    settings: { ...response.settings, [field]: enabled },
  })
  if (result.type !== 'ack' || !current()) throw new Error('Could not update daemon settings.')
  return enabled
}

export function experimentsAcknowledged(saved: string | null, legacy: unknown) {
  return saved === '1' || (!!legacy && typeof legacy === 'object' &&
    'experiments_warning_acknowledged' in legacy && legacy.experiments_warning_acknowledged === true)
}

export function showExperiments(query: string, acknowledged: boolean) {
  if (!query.trim()) return true
  const keywords = 'experiments experimental beta preview unfinished opt in early sessions & agents composer drafts save and restore unfinished composer text and attachments across sessions and devices'
  return acknowledged && query.trim().toLowerCase().split(/\s+/).every((term) => keywords.includes(term))
}

function settingsMatcher(query: string) {
  const terms = query.trim().toLowerCase().split(/\s+/)
  const page = 'daemon server remote web network expose origin token port websocket'
  return (text: string) => terms.every((term) => text.includes(term) || page.includes(term))
}

export function listenerRows(query: string, enabled: boolean, confirmed: boolean) {
  const matches = settingsMatcher(query)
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

export function daemonSections(query: string, external: boolean) {
  const matches = settingsMatcher(query)
  return {
    hosts: matches(
      'remote hosts projects tasks connect ssh server websocket running on other machines alongside local ones routes to the daemon that owns it',
    ),
    external:
      external && matches('external daemon managed outside goddard listener browser origins token'),
    awake: matches('keep awake sleep mobile web apps ac power lid closed'),
    commands: matches('custom commands terminal shell script'),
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
