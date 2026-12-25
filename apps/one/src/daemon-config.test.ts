import { expect, test } from 'bun:test'
import { daemonTreeScope, desktopPreferencesIdentity, externalDaemonConfig } from './daemon-config'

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

test('explicit preview directories have distinct desktop state identities', () => {
  const managed = externalDaemonConfig({})
  const first = desktopPreferencesIdentity(managed, '/first')
  expect(desktopPreferencesIdentity(managed, ' /first ')).toBe(first)
  expect(desktopPreferencesIdentity(managed, '/second')).not.toBe(first)
  expect(desktopPreferencesIdentity(managed)).toBe('local')
  expect(first).not.toBe('local')
  expect(desktopPreferencesIdentity({ kind: 'external', address: 'host:123', token: 'secret' }, '/first'))
    .toBe('host:123')
})
