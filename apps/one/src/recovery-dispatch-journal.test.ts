import { expect, test } from 'bun:test'
import { createRecoveryDispatchJournal } from './recovery-dispatch-journal'

function memoryStorage(): Storage {
  const values = new Map<string, string>()
  return {
    get length() {
      return values.size
    },
    clear: () => values.clear(),
    getItem: (key) => values.get(key) ?? null,
    key: (index) => [...values.keys()][index] ?? null,
    removeItem: (key) => {
      values.delete(key)
    },
    setItem: (key, value) => {
      values.set(key, value)
    },
  }
}

test('dispatch records survive reopening, isolate owners, and clear only their own attempt', () => {
  const storage = memoryStorage()
  const first = createRecoveryDispatchJournal('one', storage)
  const reopened = createRecoveryDispatchJournal('one', storage)
  const other = createRecoveryDispatchJournal('other', storage)
  const id = first.begin('task')
  expect(reopened.read('task')).toBe(id)
  expect(other.read('task')).toBeNull()
  expect(() => reopened.begin('task')).toThrow()
  expect(() => reopened.clear('task', crypto.randomUUID())).toThrow()
  reopened.clear('task', id)
  expect(first.read('task')).toBeNull()
})

test('a failed storage write cannot authorize dispatch', () => {
  const storage = memoryStorage()
  storage.setItem = () => {
    throw new Error('unavailable')
  }
  const journal = createRecoveryDispatchJournal('one', storage)
  expect(() => journal.begin('task')).toThrow()
  expect(journal.read('task')).toBeNull()
})
