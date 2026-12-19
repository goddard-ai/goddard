import { expect, test } from 'bun:test'
import { daemonBuildProfile } from './daemon-build-profile'

test('macOS build selects matching daemon profile and cargo arguments', () => {
  expect(daemonBuildProfile([])).toEqual({ directory: 'debug', cargoArgs: [] })
  expect(daemonBuildProfile(['--release'])).toEqual({
    directory: 'release',
    cargoArgs: ['--release'],
  })
  expect(() => daemonBuildProfile(['--debug'])).toThrow()
  expect(() => daemonBuildProfile(['--release', '--release'])).toThrow()
})
