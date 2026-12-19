import { expect, test } from 'bun:test'
import { createTerminalHistoryBinding, mergeTerminalHistory } from './terminal-history-binding'

const wait = () => Bun.sleep(10)

test('merges a saved tail with overlapping live output without duplicating replay', () => {
  expect(mergeTerminalHistory('one\r\ntwo\r\nthree\r\n', 'two\nthree\nfour')).toBe(
    'one\ntwo\nthree\nfour',
  )
  expect(mergeTerminalHistory('one\ntwo', 'three')).toBe('one\ntwo\nthree')
  expect(mergeTerminalHistory('one\ntwo', 'one\ntwo')).toBe('one\ntwo')
})

test('a late scope saves current output while retaining a previously saved tail', async () => {
  let scope: string | null = null
  const writes: string[] = []
  const binding = createTerminalHistoryBinding(
    {
      enabled: () => true,
      finalAllowed: () => true,
      isTargetCurrent: (expected) => scope === expected,
      readSnapshot: async () => 'two\nthree',
      open: () => ({ read: () => 'one\r\ntwo\r\n', save: (text) => writes.push(text) }),
      readLegacy: () => '',
      failed: () => {
        throw new Error('unexpected')
      },
    },
    0,
  )
  binding.bind(null, 'terminal')
  binding.started()
  binding.changed()
  await wait()
  expect(writes).toEqual([])
  scope = 'host-a'
  binding.bind(scope, 'terminal')
  await wait()
  expect(writes).toEqual(['one\ntwo\nthree'])
  binding.dispose()
})

test('explicitly clearing scrollback discards an un-restored saved tail', async () => {
  let scope: string | null = null
  const writes: string[] = []
  const binding = createTerminalHistoryBinding(
    {
      enabled: () => true,
      finalAllowed: () => true,
      isTargetCurrent: (expected) => scope === expected,
      readSnapshot: async () => 'fresh prompt',
      open: () => ({ read: () => 'old output\r\n', save: (text) => writes.push(text) }),
      readLegacy: () => '',
      failed: () => {
        throw new Error('unexpected')
      },
    },
    0,
  )
  binding.started()
  binding.cleared()
  scope = 'host-a'
  binding.bind(scope, 'terminal')
  await wait()
  expect(writes).toEqual(['fresh prompt'])
  binding.dispose()
})

test('does not write an in-flight capture after ownership or privacy changes', async () => {
  for (const privacyChange of [true, false]) {
    let scope = 'host-a'
    let allowed = true
    const reads = Promise.withResolvers<unknown>()
    const started = Promise.withResolvers<void>()
    const writes: string[] = []
    const binding = createTerminalHistoryBinding(
      {
        enabled: () => allowed,
        finalAllowed: () => allowed,
        isTargetCurrent: (expected) => scope === expected,
        readSnapshot: () => {
          started.resolve()
          return reads.promise
        },
        open: () => ({ read: () => null, save: (text) => writes.push(text) }),
        readLegacy: () => '',
        failed: () => {},
      },
      0,
    )
    binding.bind(scope, 'terminal')
    binding.started()
    await started.promise
    if (privacyChange) allowed = false
    else {
      scope = 'host-b'
      binding.bind(scope, 'terminal')
    }
    reads.resolve('sensitive')
    await wait()
    expect(writes).toEqual([])
    binding.dispose()
  }
})

test('an initially restored snapshot is not prepended again on save', async () => {
  const writes: string[] = []
  const binding = createTerminalHistoryBinding(
    {
      enabled: () => true,
      finalAllowed: () => true,
      isTargetCurrent: () => true,
      readSnapshot: async () => 'saved\nnew',
      open: () => ({ read: () => 'saved\r\n', save: (text) => writes.push(text) }),
      readLegacy: () => '',
      failed: () => {
        throw new Error('unexpected')
      },
    },
    0,
  )
  binding.bind('local', 'terminal')
  const initial = binding.initial()!
  expect(initial.text).toBe('saved\r\n')
  binding.restored(initial)
  binding.started()
  await wait()
  expect(writes).toEqual(['saved\nnew'])
  binding.dispose()
})

test('a retained unmount attempts a final snapshot but a closed terminal does not', async () => {
  for (const retained of [true, false]) {
    const writes: string[] = []
    const binding = createTerminalHistoryBinding(
      {
        enabled: () => true,
        finalAllowed: () => retained,
        isTargetCurrent: () => true,
        readSnapshot: async () => 'last output',
        open: () => ({ read: () => null, save: (text) => writes.push(text) }),
        readLegacy: () => '',
        failed: () => {},
      },
      60_000,
    )
    binding.bind(`final-${retained}`, 'terminal')
    binding.started()
    binding.changed()
    binding.dispose()
    await wait()
    expect(writes).toEqual(retained ? ['last output'] : [])
  }
})

test('a replacement renderer fences an older final snapshot', async () => {
  const capture = Promise.withResolvers<unknown>()
  const writes: string[] = []
  const target = 'same-owner-and-terminal'
  const make = (readSnapshot: () => Promise<unknown>) =>
    createTerminalHistoryBinding(
      {
        enabled: () => true,
        finalAllowed: () => true,
        isTargetCurrent: () => true,
        readSnapshot,
        open: () => ({ read: () => null, save: (text) => writes.push(text) }),
        readLegacy: () => '',
        failed: () => {},
      },
      60_000,
    )
  const previous = make(() => capture.promise)
  previous.bind(target, 'terminal')
  previous.started()
  previous.changed()
  previous.dispose()
  const replacement = make(async () => 'newer')
  replacement.bind(target, 'terminal')
  replacement.started()
  capture.resolve('stale')
  await wait()
  expect(writes).toEqual([])
  replacement.dispose()
  await wait()
  expect(writes).toEqual(['newer'])
})

test('retry saves dirty output when a previously unknown owner becomes eligible', async () => {
  let allowed = false
  const writes: string[] = []
  const binding = createTerminalHistoryBinding(
    {
      enabled: () => allowed,
      finalAllowed: () => allowed,
      isTargetCurrent: () => true,
      readSnapshot: async () => 'output',
      open: () => ({ read: () => null, save: (text) => writes.push(text) }),
      readLegacy: () => '',
      failed: () => {},
    },
    0,
  )
  binding.bind('scope', 'terminal')
  binding.started()
  binding.changed()
  await wait()
  expect(writes).toEqual([])
  allowed = true
  binding.retry()
  await wait()
  expect(writes).toEqual(['output'])
  binding.dispose()
})

test('privacy revocation while final capture is pending prevents a late write', async () => {
  let allowed = true
  const capture = Promise.withResolvers<unknown>()
  const writes: string[] = []
  const binding = createTerminalHistoryBinding(
    {
      enabled: () => allowed,
      finalAllowed: () => allowed,
      isTargetCurrent: () => true,
      readSnapshot: () => capture.promise,
      open: () => ({ read: () => null, save: (text) => writes.push(text) }),
      readLegacy: () => '',
      failed: () => {},
    },
    60_000,
  )
  binding.bind('privacy-scope', 'terminal')
  binding.started()
  binding.changed()
  binding.dispose()
  allowed = false
  capture.resolve('private output')
  await wait()
  expect(writes).toEqual([])
})

test('clearing while a snapshot is in flight prevents old output from returning', async () => {
  const capture = Promise.withResolvers<unknown>()
  const started = Promise.withResolvers<void>()
  let reads = 0
  const writes: string[] = []
  const binding = createTerminalHistoryBinding(
    {
      enabled: () => true,
      finalAllowed: () => false,
      isTargetCurrent: () => true,
      readSnapshot: () => {
        reads++
        if (reads === 1) {
          started.resolve()
          return capture.promise
        }
        return Promise.resolve('new prompt')
      },
      open: () => ({ read: () => 'old\r\n', save: (text) => writes.push(text) }),
      readLegacy: () => '',
      failed: () => {},
    },
    0,
  )
  binding.bind('clear-scope', 'terminal')
  binding.started()
  await started.promise
  binding.cleared()
  capture.resolve('old')
  await wait()
  expect(writes).toEqual(['new prompt'])
  binding.dispose()
})
