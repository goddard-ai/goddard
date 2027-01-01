import { expect, test } from 'bun:test'
import {
  checkDistributionMetadata,
  checkDistributionSignature,
  distributionOptions,
} from './preview-distribution'

test('distribution verification requires an explicit team and release profile', () => {
  expect(distributionOptions(['--release']).team).toBeUndefined()
  expect(
    distributionOptions(['--distribution-team', 'A23456789Z', '--outdir', 'stage', '--release']),
  ).toEqual({
    team: 'A23456789Z',
    flags: ['--outdir', 'stage', '--release'],
  })
  for (const args of [
    ['--distribution-team', 'A23456789Z'],
    ['--release', '--distribution-team'],
    ['--release', '--distribution-team', 'not a team'],
    ['--release', '--distribution-team', 'A23456789Z', '--distribution-team', 'B23456789Z'],
  ])
    expect(() => distributionOptions(args)).toThrow()
})

test('distribution metadata needs both a hardened code directory and timestamp', () => {
  const runtime =
    'CodeDirectory v=20500 size=250 flags=0x10000(runtime) hashes=1+7 location=embedded'
  const timestamp = 'Timestamp=Dec 29, 2026 at 12:00:00'
  expect(() => checkDistributionMetadata(runtime + '\n' + timestamp, 'app')).not.toThrow()
  expect(() => checkDistributionMetadata(runtime + '\nSigned Time=Today', 'agent')).toThrow(
    'timestamp',
  )
  expect(() =>
    checkDistributionMetadata('CodeDirectory flags=0x2(adhoc)\n' + timestamp, 'helper'),
  ).toThrow('runtime')
})

test.skipIf(process.platform !== 'darwin')(
  'a signed system binary cannot satisfy the requested Developer ID team',
  () => {
    expect(() => checkDistributionSignature('/usr/bin/true', 'XXXXXXXXXX', 'MacOS/One')).toThrow(
      'Developer ID',
    )
  },
)
