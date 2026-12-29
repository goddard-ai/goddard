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
    GODDARD_DEV_DATA_DIR: '/own',
    GODDARD_DATA_DIR: '/own',
    GODDARD_DAEMON_TOKEN: 'credential',
    GODDARD_APP_EXECUTABLE: '/app',
    PATH: '/bin',
  })
  expect(environment.GODDARD_DATA_DIR).toBe('/inherited')
})

test('without an explicit desktop override, ignore the serving daemon data directory', () => {
  const result = managedDaemonEnvironment(
    { GODDARD_DATA_DIR: '/serving', GODDARD_DEV_DATA_DIR: '  ', PATH: '/bin' },
    'token',
    '/app',
  )
  expect(result.GODDARD_DATA_DIR).toBeUndefined()
  expect(result.GODDARD_DEV_DATA_DIR).toBeUndefined()
  expect(result.PATH).toBe('/bin')
})

test('packaged startup isolates migrations and both database profiles under the resolved preview path', () => {
  const environment = { HOME: '/user', GODDARD_DEV_DATA_DIR: '/alias', GODDARD_DATA_DIR: '/debug' }
  expect(managedDaemonEnvironment(environment, 'token', '/app', '/private/preview')).toMatchObject({
    HOME: '/private/preview',
    GODDARD_DEV_DATA_DIR: '/private/preview',
    GODDARD_DATA_DIR: '/private/preview',
  })
  expect(managedDaemonEnvironment(environment, 'token', '/app').HOME).toBe('/user')
  expect(() => managedDaemonEnvironment(environment, 'token', '/app', null)).toThrow()
})
