import { expect, test } from 'bun:test'
import { watchRuntimePresence } from './runtime-presence'

test('presence checks detect a missing or replaced runtime without overlapping', async () => {
  let owner: string | null = 'old'
  let resolve!: (runtime: string | null) => void
  let calls = 0
  let missing = 0
  let replaced = 0
  const watch = watchRuntimePresence({
    intervalMs: 60_000,
    current: () => owner,
    probe: () => {
      calls++
      return new Promise((done) => { resolve = done })
    },
    missing: () => { missing++ },
    replaced: () => { replaced++ },
  })
  const first = watch.check()
  await watch.check()
  expect(calls).toBe(1)
  resolve(null)
  await first
  expect(missing).toBe(1)
  const second = watch.check()
  resolve('new')
  await second
  expect(replaced).toBe(1)
  const stale = watch.check()
  owner = 'new'
  resolve(null)
  await stale
  expect(missing).toBe(1)
  owner = null
  await watch.check()
  expect(calls).toBe(3)
  watch.stop()
})

test('failed and stopped checks do not report a lost runtime', async () => {
  let reject!: (error: Error) => void
  let resolve!: (runtime: string | null) => void
  let reports = 0
  const watch = watchRuntimePresence({
    intervalMs: 60_000,
    current: () => 'runtime',
    probe: () => new Promise((done, fail) => { resolve = done; reject = fail }),
    missing: () => { reports++ },
    replaced: () => { reports++ },
  })
  const check = watch.check()
  reject(new Error('disconnected'))
  await check
  const late = watch.check()
  watch.stop()
  resolve(null)
  await late
  await watch.check()
  expect(reports).toBe(0)
})
