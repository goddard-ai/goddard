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
  if (typeof local === 'string' || local.transport !== 'stdio')
    throw new Error('Invalid local MCP fixture.')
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
  const request = JSON.stringify({ jsonrpc: '2.0', id: 7, method: 'tools/list', params: {} })
  const reply = JSON.stringify({ jsonrpc: '2.0', id: 7, result: { tools: [] } })
  let calls = 0
  const fixture = Bun.serve({
    hostname: '127.0.0.1',
    port: 0,
    async fetch(incoming) {
      calls++
      if (
        incoming.method !== 'POST' ||
        new URL(incoming.url).pathname !== '/fixture' ||
        incoming.headers.has('authorization') ||
        incoming.headers.get('x-fixture') !== 'offline-marker' ||
        (await incoming.text()) !== request
      )
        return new Response(null, { status: 400 })
      return new Response(reply, { headers: { 'Content-Type': 'application/json' } })
    },
  })
  try {
    const upstream = 'http://127.0.0.1:' + fixture.port + '/fixture'
    const remote = await write(added, {
      id: added.id,
      name: 'Renamed tools',
      providers: ['copilot'],
      transport: 'http',
      url: upstream,
      headers: { 'X-Fixture': 'offline-marker' },
    })
    const proxy = await entry()
    if (
      !remote ||
      !/^http:\/\/127\.0\.0\.1:\d+\/mcp\/smoke-tools$/.test(proxy?.url) ||
      !proxy.headers?.Authorization ||
      JSON.stringify(proxy).includes(upstream) ||
      JSON.stringify(proxy).includes('offline-marker')
    )
      throw new Error('The HTTP server did not use the local proxy exclusively.')
    // A running provider can retain its original endpoint across opt-out.
    // Exercise that same endpoint even after the daemon removes the file entry.
    async function invoke(enabled: boolean) {
      const before = calls
      const result = await fetch(proxy.url, {
        method: 'POST',
        headers: { ...proxy.headers, 'Content-Type': 'application/json' },
        body: request,
        signal: AbortSignal.timeout(5000),
        redirect: 'error',
      })
      const text = await result.text()
      if (enabled) {
        if (result.status !== 200 || text !== reply || calls !== before + 1)
          throw new Error('The proxy did not relay exactly one MCP tools request and response.')
      } else if (result.status !== 404 || calls !== before) {
        throw new Error('A disabled or removed integration still accepted an MCP request.')
      }
    }
    await invoke(true)
    await daemonSwitch('integrations_enabled', client, false)
    if (await entry()) throw new Error('Disabled integration remained in provider configuration.')
    await invoke(false)
    await daemonSwitch('integrations_enabled', client, true)
    if (!(await entry())) throw new Error('Re-enabling integrations lost the assignment.')
    await invoke(true)
    const revoked = await write(remote, { ...remote, providers: [] })
    if (!revoked || (await entry()))
      throw new Error('Revoking provider access did not remove the server.')
    if (await write(revoked)) throw new Error('Custom integration remained after removal.')
    await invoke(false)
  } finally {
    await fixture.stop(true)
  }
  console.log(
    'Packaged daemon passed MCP catalog, stdio delivery, HTTP proxy isolation, opt-out, grant revocation and removal.',
  )
}
