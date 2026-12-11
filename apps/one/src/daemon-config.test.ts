import { expect, test } from 'bun:test'
import { externalDaemonConfig } from './daemon-config'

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
