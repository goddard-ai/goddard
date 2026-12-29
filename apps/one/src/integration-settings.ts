import type {
  Command,
  IntegrationSnapshot,
  McpServerSetting,
  ProviderKind,
  WakuClient,
} from '@waku/client'
import type { CodingValues } from './coding-providers'
import { providerKinds } from './model-discovery'

export type IntegrationChange =
  | Extract<
      Command,
      {
        type:
          | 'connectIntegration'
          | 'disconnectIntegration'
          | 'startIntegrationAuth'
          | 'setIntegrationProviders'
      }
    >
  | { type: 'server'; original?: McpServerSetting; replacement?: McpServerSetting }

export function toggleGrant(grants: ProviderKind[] = [], provider: ProviderKind) {
  return grants.includes(provider)
    ? grants.filter((item) => item !== provider)
    : [...grants, provider]
}

export async function installedAgents(client: WakuClient, coding: CodingValues) {
  const eligible = providerKinds.filter((kind) => kind !== 'pi' && !coding.disabled.includes(kind))
  const installed = await Promise.all(
    eligible.map(async (provider) => {
      try {
        const reply = await client.request({
          type: 'probeProvider',
          provider,
          binaryOverride: coding.paths[provider] ?? null,
          discoverModels: false,
          probeVersion: false,
        })
        return reply.type === 'providerProbe' && reply.probe.installed
      } catch {
        return false
      }
    }),
  )
  return eligible.filter((_, index) => installed[index])
}

export async function integrationCatalog(client: WakuClient) {
  const result = await client.request({ type: 'listIntegrations' })
  if (result.type !== 'integrations') throw new Error('Could not load integrations.')
  return result.snapshots
}

// Read at the gesture boundary. Editing a stale server must never overwrite
// headers, credentials or grants changed by another settings window.
export async function changeIntegration(
  client: WakuClient,
  change: IntegrationChange,
  catalog: IntegrationSnapshot[],
  current: () => boolean,
) {
  const read = await client.request({ type: 'getSettings' })
  if (read.type !== 'settings' || !read.settings.integrations_enabled || !current())
    throw new Error('Integrations unavailable.')
  const settings = read.settings
  let command: Command
  if (change.type === 'server') {
    const { original, replacement } = change
    const servers = [...(settings.mcp_servers ?? [])]
    const id = original?.id ?? replacement?.id
    const index = servers.findIndex((row) => row.id === id)
    if (
      !id ||
      (replacement && replacement.id !== id) ||
      JSON.stringify(servers[index]) !== JSON.stringify(original) ||
      (!original && catalog.some((row) => row.id === id))
    )
      throw new Error('Server configuration changed.')
    if (!replacement) servers.splice(index, 1)
    else if (original) servers[index] = replacement
    else servers.push(replacement)
    command = { type: 'updateSettings', settings: { ...settings, mcp_servers: servers } }
  } else {
    const entry = catalog.find((row) => row.id === change.id)
    const saved = settings.integrations?.find((row) => row.id === change.id)
    if (
      !entry ||
      JSON.stringify(entry.configured ?? undefined) !== JSON.stringify(saved) ||
      (change.type === 'connectIntegration') === !!saved
    )
      throw new Error('Integration configuration changed.')
    command = change
  }
  const reply = await client.request(command)
  if (reply.type !== 'ack') throw new Error('Could not update integrations.')
}

function lines(value: string) {
  return value
    .split('\n')
    .map((line) => line.trim())
    .filter(Boolean)
}

function pairs(value: string) {
  const entries: [string, string][] = []
  for (const line of lines(value)) {
    const index = line.indexOf('=')
    const key = line.slice(0, index).trim()
    if (index < 1 || !key) return
    entries.push([key, line.slice(index + 1).trim()])
  }
  return Object.fromEntries(entries)
}

function serialize(values?: Record<string, string>) {
  return Object.entries(values ?? {})
    .map(([key, value]) => key + '=' + value)
    .join('\n')
}

export function serverDraft(original?: McpServerSetting, defaults: ProviderKind[] = []) {
  const local = original?.transport === 'stdio' ? original : undefined
  const remote = original?.transport === 'http' ? original : undefined
  return {
    original,
    name: original?.name || original?.id || '',
    transport: original?.transport ?? 'stdio',
    providers: original ? (original.providers ?? []) : defaults,
    command: local?.command ?? '',
    args: local?.args?.join('\n') ?? '',
    env: serialize(local?.env),
    url: remote?.url ?? '',
    headers: serialize(remote?.headers),
  }
}

export function parseServer(draft: ReturnType<typeof serverDraft>, taken: string[]) {
  const name = draft.name.trim()
  const id =
    draft.original?.id ??
    name
      .replace(/[^A-Za-z0-9_]+/g, '-')
      .replace(/^-|-$/g, '')
      .toLowerCase()
  if (!id) return 'mcp_servers.name_required'
  if (!draft.original && taken.includes(id)) return 'mcp_servers.name_in_use'
  const base = { id, name, providers: draft.providers }
  if (draft.transport === 'stdio') {
    const command = draft.command.trim()
    if (!command) return 'mcp_servers.command_required'
    const env = pairs(draft.env)
    if (!env) return 'mcp_servers.pairs_invalid'
    return { ...base, transport: 'stdio' as const, command, env, args: lines(draft.args) }
  }
  const url = draft.url.trim()
  if (!/^https?:\/\//.test(url)) return 'mcp_servers.url_invalid'
  const headers = pairs(draft.headers)
  if (!headers) return 'mcp_servers.pairs_invalid'
  return { ...base, transport: 'http' as const, url, headers }
}
