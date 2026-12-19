import { test, expect } from 'bun:test'
import { historyNamespace, historyPath, scheduleHistory, terminalHistoryAllowed } from './terminal-history-store'
import { boundedText } from './terminal-scrollback-snapshot'
import { relaunchTerminal } from './terminal-relaunch'

test('history files are isolated by endpoint, and a fresh shell inherits its stable history key', () => {
  const values = new Map<string, string>()
  const storage = {
    getItem: (key: string) => values.get(key),
    setItem: (key: string, value: string) => values.set(key, value),
  } as unknown as Storage
  const local = historyNamespace(storage, 'local')
  const other = historyNamespace(storage, 'other')
  expect(local).toEqual(historyNamespace(storage, 'local'))
  const id = crypto.randomUUID()
  expect(historyPath('/fixture', local, id)).not.toEqual(historyPath('/fixture', other, id))
  expect(() => historyPath('/fixture', local, '../state')).toThrow()
  const item = relaunchTerminal(
    {
      id,
      cwd: '/work',
      title: 'shell',
      exited: false,
      error: null,
      resume: true,
      shell: { workingDirectory: '/work', running: false, lastExit: null },
    },
    [],
    [],
  )!
  expect(item.scrollbackId).toBe(id)
  expect(item.id).not.toBe(id)
})
test('coalesces bursts, skips alternate screens and unchanged output, and persists an empty clear', async () => {
  const writes: string[] = []
  let snapshot: string | null = 'one'
  let reads = 0
  const job = scheduleHistory(
    {
      enabled: () => true,
      read: async () => {
        reads++
        return snapshot
      },
      save: (text) => writes.push(text),
      failed: () => {
        throw Error()
      },
    },
    0,
  )
  job.changed()
  job.changed()
  await Bun.sleep(10)
  expect(reads).toBe(1)
  for (const text of ['one', null, '']) {
    snapshot = text
    job.changed()
    await Bun.sleep(10)
  }
  job.dispose()
  expect(writes).toEqual(['one', ''])
})
test('close or revoked persistence during a pending capture prevents late writes', async () => {
  for (const closing of [true, false]) {
    let enabled = true
    const writes: string[] = []
    const gate = Promise.withResolvers<string>()
    const started = Promise.withResolvers<void>()
    const job = scheduleHistory(
      {
        enabled: () => enabled,
        read: () => {
          started.resolve()
          return gate.promise
        },
        save: (text) => writes.push(text),
        failed: () => {},
      },
      0,
    )
    job.changed()
    await started.promise
    if (closing) job.dispose()
    else enabled = false
    gate.resolve('late')
    await Bun.sleep(1)
    job.dispose()
    expect(writes).toEqual([])
  }
})
test('saved plain text strips controls and cuts oversized snapshots at a line boundary', () => {
  expect(boundedText('界'.repeat(60000) + '\nlast\tline\x1b')).toBe('last line')
})

test('history belongs only to standalone terminals and known non-private tasks', () => {
  const tasks = [{ id: 'public' }, { id: 'private', incognito: true }]
  expect(terminalHistoryAllowed(undefined, tasks)).toBe(true)
  expect(terminalHistoryAllowed('public', tasks)).toBe(true)
  expect(terminalHistoryAllowed('private', tasks)).toBe(false)
  expect(terminalHistoryAllowed('missing', tasks)).toBe(false)
  expect(terminalHistoryAllowed('public', [...tasks, { id: 'public', incognito: true }])).toBe(false)
})
