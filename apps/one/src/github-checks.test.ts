import { expect, test } from 'bun:test'
import { checkDestination, checkDuration } from './github-checks'

test('PR checks prefer an enabled Activity run, then a safe external check URL', () => {
  const url = 'https://checks.example/project/12'
  expect(checkDestination({ runId: 12, url }, true)).toEqual({ run: 12 })
  expect(checkDestination({ runId: 12, url }, false)).toEqual({ url })
  expect(checkDestination({ runId: 12 }, false)).toBeUndefined()
  expect(checkDestination({ url }, true)).toEqual({ url })
  for (const invalid of ['', 'file:///private/item', 'https://user@host.test/log', 'malformed']) {
    expect(checkDestination({ url: invalid, runId: 0 }, true)).toBeUndefined()
  }
})

test('PR check durations use desktop second, minute and hour boundaries', () => {
  expect([0, 59, 60, 83, 3599, 3600, 3725].map(checkDuration)).toEqual([
    '0s',
    '59s',
    '1m 0s',
    '1m 23s',
    '59m 59s',
    '1h 0m',
    '1h 2m',
  ])
})
