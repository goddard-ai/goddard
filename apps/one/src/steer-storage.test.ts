import { expect, test } from 'bun:test'
import { createSteerDeliveryLedger } from './steer-delivery-ledger'
import { createSteerPreviewIndex } from './steer-preview-index'

test('interleaved daemon writes retain other hosts’ steering records after reopening', () => {
  const original = Object.getOwnPropertyDescriptor(globalThis, 'localStorage')
  const data = new Map<string, string>()
  const storage = {
    getItem: (key: string) => data.get(key) ?? null,
    setItem: (key: string, value: string) => data.set(key, value),
  }
  Object.defineProperty(globalThis, 'localStorage', { configurable: true, value: storage })
  try {
    for (const open of [createSteerDeliveryLedger, createSteerPreviewIndex]) {
      const local = open('local')
      const remote = open('remote')
      local.add('shared', 'first')
      remote.add('shared', 'second')
      expect([...open('local').ids('shared')]).toEqual(['first'])
      local.remove('shared', 'first')
      expect([...open('remote').ids('shared')]).toEqual(['second'])
      remote.remove('shared', 'second')
      expect(open('local').ids('shared').size).toBe(0)
    }
    const ledger = createSteerDeliveryLedger('remote')
    storage.getItem = () => {
      throw new Error('unavailable')
    }
    expect(ledger.add('shared', 'third')).toBe(false)
    expect(ledger.has('shared', 'third')).toBe(false)
  } finally {
    if (original) Object.defineProperty(globalThis, 'localStorage', original)
    else Reflect.deleteProperty(globalThis, 'localStorage')
  }
})
