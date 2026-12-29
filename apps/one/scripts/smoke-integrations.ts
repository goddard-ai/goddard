import type { McpServerSetting, WakuClient } from '@waku/client'
import { join } from 'node:path'
import { daemonSwitch } from '../src/daemon-settings'
import {
  changeIntegration,
  integrationCatalog,
  parseServer,
  serverDraft,
} from '../src/integration-settings'

export async function checkIntegrations(client: WakuClient, home: string) {
  await daemonSwitch('integrations_enabled', client, true)
  const catalog = await integrationCatalog(client)
  if (!catalog.length || catalog.some((item) => !item.id || !item.variants.length))
    throw new Error('The integration catalog is missing service variants.')
  const draft = serverDraft(undefined, ['copilot'])
  const local = parseServer(
    { ...draft, name: 'Smoke tools', command: '/usr/bin/false', args: 'two words' },
    catalog.map((item) => item.id),
  )
  if (typeof local === 'string') throw new Error('Invalid local MCP fixture.')
  const id = local.id
  const config = Bun.file(join(home, '.copilot/mcp-config.json'))
  const entry = async () =>
    (await config.exists()) && (await config.json()).mcpServers?.['goddard_' + id]
  async function write(original?: McpServerSetting, replacement?: McpServerSetting) {
    await changeIntegration(
      client,
      { type: 'server', original, replacement },
      catalog,
      () => client.connected,
    )
    const result = await client.request({ type: 'getSettings' })
    if (result.type !== 'settings') throw new Error('Could not read MCP settings.')
    return result.settings.mcp_servers?.find((row) => row.id === id)
  }
  const added = await write(undefined, local)
  const delivered = await entry()
  if (!added || delivered?.command !== local.command || delivered.args?.[0] !== 'two words')
    throw new Error('The packaged daemon did not deliver the stdio server.')
  const remote = await write(added, {
    id: added.id,
    name: 'Renamed tools',
    providers: ['copilot'],
    transport: 'http',
    url: 'https://fixture.invalid/mcp',
    headers: { 'X-Fixture': 'offline-marker' },
  })
  const proxy = await entry()
  if (
    !remote ||
    !/^http:\/\/127\.0\.0\.1:\d+\/mcp\/smoke-tools$/.test(proxy?.url) ||
    /fixture.invalid|offline-marker/.test(JSON.stringify(proxy))
  )
    throw new Error('The HTTP server did not use the local proxy exclusively.')
  await daemonSwitch('integrations_enabled', client, false)
  if (await entry()) throw new Error('Disabled integration remained in provider configuration.')
  await daemonSwitch('integrations_enabled', client, true)
  if (!(await entry())) throw new Error('Re-enabling integrations lost the assignment.')
  const revoked = await write(remote, { ...remote, providers: [] })
  if (!revoked || (await entry()))
    throw new Error('Revoking provider access did not remove the server.')
  if (await write(revoked)) throw new Error('Custom integration remained after removal.')
  console.log(
    'Packaged daemon passed MCP catalog, stdio delivery, HTTP proxy isolation, opt-out, grant revocation and removal.',
  )
}
