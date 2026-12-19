import { expect, test } from 'bun:test'
import { daemonTreeScope, externalDaemonConfig } from './daemon-config'

test('requires a complete external daemon configuration without revealing its token', () => {
  expect(externalDaemonConfig({})).toEqual({ kind: 'unconfigured' })
  expect(
    externalDaemonConfig({
      GODDARD_DAEMON_ADDRESS: ' 127.0.0.1:1 ',
      GODDARD_DAEMON_TOKEN: 'secret',
    }),
  ).toEqual({ kind: 'external', address: '127.0.0.1:1', token: 'secret' })
  const missingAddress = externalDaemonConfig({
    GODDARD_DAEMON_ADDRESS: ' ',
    GODDARD_DAEMON_TOKEN: 'secret',
  })
  expect(missingAddress.kind).toBe('invalid')
  expect(JSON.stringify(missingAddress)).not.toContain('secret')
  expect(externalDaemonConfig({ GODDARD_DAEMON_ADDRESS: '127.0.0.1:1' }).kind).toBe('invalid')
})

test('file tree storage scopes external daemons without storing their credentials', async () => {
  const first = { kind: 'external', address: 'server:123', token: 'secret-one' } as const
  const scope = await daemonTreeScope(first)
  expect(scope).toBe(await daemonTreeScope(first))
  expect(scope).not.toContain('secret-one')
  expect(scope).not.toBe(await daemonTreeScope({ ...first, token: 'secret-two' }))
  expect(scope).not.toBe(await daemonTreeScope({ ...first, address: 'server:456' }))
  expect(await daemonTreeScope({ kind: 'unconfigured' })).toBe('local')
  expect(await daemonTreeScope({ kind: 'invalid', message: 'error' })).toBeNull()
})
