import { expect, test } from 'bun:test'
import type {
  Command,
  DaemonSettings,
  IntegrationSnapshot,
  McpServerSetting,
  WakuClient,
} from '@waku/client'
import {
  changeIntegration,
  installedAgents,
  parseServer,
  serverDraft,
  toggleGrant,
} from './integration-settings'

const service: IntegrationSnapshot = {
  id: 'linear',
  name: 'Linear',
  summary: 'Issues',
  auth: 'oauth',
  variants: [{ id: 'default', label: 'Default' }],
}
const server: McpServerSetting = {
  id: 'local-tools',
  transport: 'stdio',
  command: 'tools',
  providers: ['codex'],
  args: ['two words'],
  env: { MODE: 'offline' },
}
function fixture(values: Partial<DaemonSettings> = {}) {
  const writes: Command[] = []
  const client = {
    async request(command: Command) {
      if (command.type === 'getSettings')
        return { type: 'settings', settings: { integrations_enabled: true, ...values } }
      writes.push(command)
      return { type: 'ack' }
    },
  } as unknown as WakuClient
  return { client, writes }
}

test('custom server editor matches desktop IDs, preserves identities and validates each transport', () => {
  const draft = {
    ...serverDraft(),
    name: '  Local / Tools! ',
    command: '  tools ',
    args: ' two words\n\n --local ',
    env: 'MODE = a=b',
  }
  expect(parseServer(draft, [])).toEqual({
    ...server,
    name: 'Local / Tools!',
    providers: [],
    args: ['two words', '--local'],
    env: { MODE: 'a=b' },
  })
  expect(parseServer(draft, [server.id])).toBe('mcp_servers.name_in_use')
  expect(parseServer({ ...draft, name: 'Linear' }, [service.id])).toBe('mcp_servers.name_in_use')
  expect(parseServer({ ...draft, name: '---' }, [])).toBe('mcp_servers.name_required')
  expect(parseServer({ ...draft, env: 'a=b\nmissing delimiter' }, [])).toBe(
    'mcp_servers.pairs_invalid',
  )
  expect(parseServer({ ...draft, command: ' ' }, [])).toBe('mcp_servers.command_required')
  const remote = {
    ...serverDraft(server),
    transport: 'http' as const,
    name: 'Renamed',
    url: 'https://fixture.invalid',
    headers: 'X-Test=fixture',
  }
  expect(parseServer(remote, [server.id])).toEqual({
    id: server.id,
    transport: 'http',
    name: 'Renamed',
    providers: ['codex'],
    url: remote.url,
    headers: { 'X-Test': 'fixture' },
  })
  expect(parseServer({ ...remote, headers: '=value' }, [])).toBe('mcp_servers.pairs_invalid')
  expect(parseServer({ ...remote, url: 'file:///tmp' }, [])).toBe('mcp_servers.url_invalid')
})

test('a stale editor, retired window or disabled experiment cannot write server settings', async () => {
  for (const [current, settings] of [
    [true, { mcp_servers: [{ ...server, env: { MODE: 'changed' } }] }],
    [true, { mcp_servers: [] }],
    [false, { mcp_servers: [server] }],
    [true, { integrations_enabled: false, mcp_servers: [server] }],
  ] as const) {
    const { client, writes } = fixture({ ...settings, mcp_servers: [...settings.mcp_servers] })
    await expect(
      changeIntegration(client, { type: 'server', original: server }, [service], () => current),
    ).rejects.toThrow()
    expect(writes).toEqual([])
  }
})

test('official service changes use dedicated commands and reject superseded provider grants', async () => {
  const configured = {
    id: service.id,
    variantId: 'default',
    auth: 'connected' as const,
    providers: ['claude' as const],
  }
  const { client, writes } = fixture({ integrations: [configured] })
  const command = {
    type: 'setIntegrationProviders' as const,
    id: service.id,
    providers: toggleGrant(configured.providers, 'codex'),
  }
  await expect(changeIntegration(client, command, [service], () => true)).rejects.toThrow()
  const catalog = [{ ...service, configured }]
  await changeIntegration(client, command, catalog, () => true)
  await changeIntegration(
    client,
    { type: 'disconnectIntegration', id: service.id },
    catalog,
    () => true,
  )
  expect(writes).toEqual([
    { ...command, providers: ['claude', 'codex'] },
    { type: 'disconnectIntegration', id: 'linear' },
  ])
  expect(toggleGrant(command.providers, 'claude')).toEqual(['codex'])
})

test('provider chips exclude disabled, absent and Pi agents without probing models or versions', async () => {
  const probes: Command[] = []
  const client = {
    async request(command: Extract<Command, { type: 'probeProvider' }>) {
      probes.push(command)
      return { type: 'providerProbe', probe: { installed: command.provider === 'claude' } }
    },
  } as unknown as WakuClient
  expect(
    await installedAgents(client, {
      disabled: ['codex'],
      paths: { claude: '/fixture' },
      titles: {},
    }),
  ).toEqual(['claude'])
  for (const probe of probes) {
    expect(probe).toMatchObject({ discoverModels: false, probeVersion: false })
    if (probe.type === 'probeProvider') expect(['pi', 'codex']).not.toContain(probe.provider)
  }
})
