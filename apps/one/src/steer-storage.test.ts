import { expect, test } from 'bun:test'
import type { Command, WakuClient } from '@waku/client'
import { createFollowUpStore } from './follow-up-store'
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

test('one accepted steer cannot hide a second unresolved delivery after reconnect', async () => {
  const original = Object.getOwnPropertyDescriptor(globalThis, 'localStorage')
  const data = new Map<string, string>()
  Object.defineProperty(globalThis, 'localStorage', {
    configurable: true,
    value: {
      getItem: (key: string) => data.get(key) ?? null,
      setItem: (key: string, value: string) => data.set(key, value),
    },
  })
  try {
    const ledger = createSteerDeliveryLedger('remote')
    ledger.add('task', 'unresolved')
    ledger.add('task', 'accepted')
    const session = {
      id: 'task', status: 'failed', turns: [], messages: [{ id: 'accepted' }],
      queued_messages: [{ id: 'unresolved', durable: true, content: 'review' }],
    }
    const store = createFollowUpStore(() => {}, async () => {}, async () => {}, 'remote')
    store.setClient({
      connected: true,
      async request(command: Command) {
        if (command.type === 'hydrateSession') return { type: 'session', session }
        if (command.type === 'setDesktopQueuedPrompt' && command.message === null) {
          session.queued_messages = session.queued_messages.filter(row => row.id !== command.queuedMessageId)
          return { type: 'ack' }
        }
        throw new Error(command.type)
      },
    } as unknown as WakuClient)
    await store.refresh('task')
    expect(store.errors.task).toContain('could not be confirmed')
    expect([...createSteerDeliveryLedger('remote').ids('task')]).toEqual(['unresolved'])
    await store.remove('task', 'unresolved')
    await Bun.sleep(0)
    expect(store.errors.task).toBeUndefined()
    expect(createSteerDeliveryLedger('remote').ids('task').size).toBe(0)
    store.setClient(null)
  } finally {
    if (original) Object.defineProperty(globalThis, 'localStorage', original)
    else Reflect.deleteProperty(globalThis, 'localStorage')
  }
})
