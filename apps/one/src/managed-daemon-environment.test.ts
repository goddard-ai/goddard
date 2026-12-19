import { expect, test } from 'bun:test'
import { managedDaemonEnvironment } from './managed-daemon-environment'

test('development daemon uses the same explicit data directory as desktop settings', () => {
  const environment = {
    GODDARD_DEV_DATA_DIR: ' /own ',
    GODDARD_DATA_DIR: '/inherited',
    PATH: '/bin',
  }
  const result = managedDaemonEnvironment(environment, 'credential', '/app')
  expect(result).toMatchObject({
    GODDARD_DATA_DIR: '/own',
    GODDARD_DAEMON_TOKEN: 'credential',
    GODDARD_APP_EXECUTABLE: '/app',
    PATH: '/bin',
  })
  expect(environment.GODDARD_DATA_DIR).toBe('/inherited')
})

test('without a development override, preserve the normal daemon environment', () => {
  expect(
    managedDaemonEnvironment({ GODDARD_DATA_DIR: '/debug' }, 'token', '/app').GODDARD_DATA_DIR,
  ).toBe('/debug')
})
