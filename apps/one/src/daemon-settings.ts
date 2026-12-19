import type { WakuClient } from '@waku/client'

export async function keepAwake(
  client: WakuClient,
  enabled?: boolean,
  current: () => boolean = () => true,
) {
  // updateSettings replaces the document. Read it at the time of the
  // gesture so changes made since opening Settings are retained.
  const response = await client.request({ type: 'getSettings' })
  if (response.type !== 'settings' || !current()) throw new Error('Daemon settings unavailable.')
  if (enabled === undefined || response.settings.keep_awake === enabled)
    return response.settings.keep_awake
  const result = await client.request({
    type: 'updateSettings',
    settings: { ...response.settings, keep_awake: enabled },
  })
  if (result.type !== 'ack' || !current()) throw new Error('Could not update Keep awake.')
  return enabled
}

export function daemonSections(query: string, external: boolean) {
  const terms = query.toLowerCase().trim().split(/\s+/)
  const matches = (text: string) =>
    terms.every((term) => ('daemon settings ' + text).includes(term))
  return {
    listener:
      !external &&
      matches(
        'expose managed daemon listener access port allowed browser origins websocket network connection details token local hostname qr code',
      ),
    hosts: matches('remote hosts projects tasks connect ssh server websocket'),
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
