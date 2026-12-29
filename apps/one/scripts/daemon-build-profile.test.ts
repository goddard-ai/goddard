import { expect, test } from 'bun:test'
import { daemonBuildProfile, previewBuildOptions } from './daemon-build-profile'

test('macOS build selects matching daemon profile and cargo arguments', () => {
  expect(daemonBuildProfile([])).toEqual({ directory: 'debug', cargoArgs: [] })
  expect(daemonBuildProfile(['--release'])).toEqual({
    directory: 'release',
    cargoArgs: ['--release'],
  })
  expect(() => daemonBuildProfile(['--debug'])).toThrow()
  expect(() => daemonBuildProfile(['--release', '--release'])).toThrow()
})

test('isolated preview packaging reads exactly the One output directory for either profile', () => {
  expect(previewBuildOptions([], '/app')).toMatchObject({
    bundle: '/app/.one/native/macos/Goddard.app',
    oneArgs: [],
  })
  for (const flags of [
    ['--release', '--outdir', '/tmp/isolated build'],
    ['--outdir', '/tmp/isolated build', '--release'],
  ]) {
    expect(previewBuildOptions(flags, '/app')).toEqual({
      profile: daemonBuildProfile(['--release']),
      bundle: '/tmp/isolated build/macos/Goddard.app',
      oneArgs: ['--outdir', '/tmp/isolated build'],
    })
  }
  expect(previewBuildOptions(['--outdir', 'stage'], '/app').bundle).toBe(
    process.cwd() + '/stage/macos/Goddard.app',
  )
  for (const flags of [
    ['--outdir'],
    ['--outdir', '--release'],
    ['--outdir', 'one', '--outdir', 'two'],
  ])
    expect(() => previewBuildOptions(flags, '/app')).toThrow()
})
