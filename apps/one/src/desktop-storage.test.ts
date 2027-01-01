import { expect, test } from 'bun:test'
import { desktopStorage } from './desktop-storage'

test('reopens desktop journals and enumerates them without touching framework storage', () => {
  const store = new Map([['framework', 'keep']])
  let scans = 0
  const native = {
    getAllKeys() {
      scans++
      return [...store.keys()]
    },
    getItem: (key: string) => store.get(key) ?? null,
    setItem: (key: string, value: string) => {
      store.set(key, value)
    },
    removeItem: (key: string) => {
      store.delete(key)
    },
  }
  const storage = desktopStorage(native)
  storage.setItem('draft', 'hello')
  storage.setItem('receipt', '')
  const reopened = desktopStorage(native)
  expect(reopened.getItem('draft')).toBe('hello')
  expect(reopened.getItem('receipt')).toBe('')
  expect(reopened.getItem('framework')).toBeNull()
  expect(reopened.length).toBe(2)
  expect(reopened.key(0)).toBe('draft')
  expect(reopened.key(1)).toBe('receipt')
  expect(scans).toBe(1)
  reopened.removeItem('draft')
  expect(reopened.key(0)).toBe('receipt')
  expect(reopened.key(1)).toBeNull()
  reopened.setItem('draft', 'new')
  expect(reopened.length).toBe(2)
  reopened.clear()
  expect([...store]).toEqual([['framework', 'keep']])
})
