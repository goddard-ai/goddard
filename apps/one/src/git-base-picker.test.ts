import type { ConnectionStateListener } from '@waku/client'
import { expect, test } from 'bun:test'
import { watchBasePicker, type BasePickerChoices } from './git-base-picker'
import { beginGitOperation } from './git-operation'

const checkout = 'east/base-picker'
function visit(connected = true) {
  const listeners = new Set<ConnectionStateListener>()
  const events: string[] = []
  const client = {
    connected,
    subscribeConnectionState(listener: ConnectionStateListener) {
      listeners.add(listener)
      listener(client.connected ? 'connected' : 'disconnected')
      return () => listeners.delete(listener)
    },
  }
  let current = true
  let choices: BasePickerChoices | undefined
  const response = Promise.withResolvers<{ branch: string; names: string[] }>()
  const stop = watchBasePicker(
    {
      checkout,
      client,
      syncScope: { current: () => current },
      load() {
        events.push('load')
        return response.promise
      },
      choose(branch, destination) {
        const finish = beginGitOperation(checkout)!
        events.push(branch + ' to ' + destination)
        finish()
      },
    },
    (result) => {
      choices = result
    },
    (message) => events.push(message),
    () => events.push('expired'),
  )
  return {
    stop,
    events,
    listeners,
    choices: () => choices,
    move: () => {
      current = false
    },
    reconnect() {
      listeners.forEach((listener) => listener('disconnected'))
      listeners.forEach((listener) => listener('connected'))
    },
    compete() {
      beginGitOperation(checkout)!()
    },
    async load() {
      response.resolve({ branch: 'topic', names: ['main', 'dev'] })
      await response.promise
    },
    async fail() {
      response.reject(new Error('missing branch'))
      await response.promise.catch(() => {})
    },
  }
}

for (const interrupt of ['reconnect', 'compete'] as const) {
  test(interrupt + ' discards pending branch results and invalidates visible choices', async () => {
    const pending = visit()
    pending[interrupt]()
    await pending.load()
    expect(pending.choices()).toBeUndefined()
    expect(pending.events).toEqual(['load', 'expired'])
    pending.stop()

    const visible = visit()
    await visible.load()
    const choices = visible.choices()!
    visible[interrupt]()
    expect(choices.choose('dev')).toBe(false)
    expect(visible.events).toEqual(['load', 'expired'])
    visible.stop()
  })
}

test('only a listed base may take the checkout once, independently of other hosts', async () => {
  const picker = visit()
  beginGitOperation('west/base-picker')!()
  await picker.load()
  const choices = picker.choices()!
  expect(choices.choose('unknown')).toBe(false)
  expect(choices.choose('dev')).toBe(true)
  expect(choices.choose('main')).toBe(false)
  expect(picker.events).toEqual(['load', 'topic to dev'])
  expect(picker.listeners.size).toBe(0)
  picker.stop()
})

test('closed and retargeted lists cannot dispatch and late failures stay hidden', async () => {
  const closed = visit()
  closed.stop()
  await closed.fail()
  expect(closed.events).toEqual(['load'])
  const failed = visit()
  await failed.fail()
  expect(failed.events).toEqual(['load', 'missing branch'])
  failed.stop()
  const moved = visit()
  await moved.load()
  moved.move()
  expect(moved.choices()!.choose('dev')).toBe(false)
  expect(moved.events).toEqual(['load', 'expired'])
  moved.stop()
})

test('a disconnected or already busy checkout never starts a branch read', () => {
  const offline = visit(false)
  offline.stop()
  expect(offline.events).toEqual(['expired'])
  const finish = beginGitOperation(checkout)!
  const busy = visit()
  finish()
  busy.stop()
  expect(busy.events).toEqual(['expired'])
})
