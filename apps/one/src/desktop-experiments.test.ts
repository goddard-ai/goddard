import { expect, test } from 'bun:test'
import type { DaemonSettings, WakuClient } from '@waku/client'
import { desktopExperiments } from './desktop-experiments'
import { watchDesktopWireframes } from './plan-wireframe'

const disabled = { boss: false, wireframes: false, computerUse: false, integrations: false }
const both = { wireframes_experiment_enabled: true, computer_use_experiment_enabled: true }

function fixture() {
  const reads: { resolve: (value: unknown) => void; reject: (reason: Error) => void }[] = []
  const settings = new Set<(value: Partial<DaemonSettings>) => void>()
  const status = new Set<(value: string) => void>()
  const client = {
    request(command: { type: string }) {
      expect(command.type).toBe('getSettings')
      return new Promise((resolve, reject) => reads.push({ resolve, reject }))
    },
    subscribeSettings(listener: (value: Partial<DaemonSettings>) => void) {
      settings.add(listener)
      return () => settings.delete(listener)
    },
    subscribeConnectionState(listener: (value: string) => void) {
      status.add(listener)
      listener('connected')
      return () => status.delete(listener)
    },
  } as unknown as WakuClient
  return {
    client,
    store: desktopExperiments(client),
    reads,
    listeners: () => [settings.size, status.size],
    toggle(value: Partial<DaemonSettings>) {
      for (const listener of settings) listener(value)
    },
    connect(value: string) {
      for (const listener of status) listener(value)
    },
    async reply(index: number, value: Partial<DaemonSettings>) {
      reads[index]!.resolve({ type: 'settings', settings: value })
      await Promise.resolve()
    },
  }
}

test('desktop experiment gates prefer broadcasts and distinguish opt-in from access', async () => {
  const f = fixture()
  let changes = 0
  const stop = f.store.subscribe(() => changes++)
  f.toggle({ computer_use_enabled: true })
  await f.reply(0, both)
  expect(f.store.getSnapshot()).toEqual(disabled)
  f.toggle({ computer_use_experiment_enabled: true, computer_use_enabled: false })
  expect(f.store.getSnapshot()).toEqual({ boss: false, wireframes: false, computerUse: true, integrations: false })
  f.toggle({ computer_use_experiment_enabled: true, keep_awake: true })
  expect(changes).toBe(1)
  f.toggle({ integrations_enabled: true, boss_experiment_enabled: true })
  expect(f.store.getSnapshot().boss).toBe(true)
  expect(f.store.getSnapshot().integrations).toBe(true)
  f.connect('disconnected')
  expect(f.store.getSnapshot().integrations).toBe(false)
  expect(f.store.getSnapshot().boss).toBe(false)
  stop()
})

test('disconnect clears both gates and a late read cannot reopen them on reconnect', async () => {
  const f = fixture()
  const stop = f.store.subscribe(() => {})
  await f.reply(0, both)
  expect(f.store.getSnapshot()).toEqual({ boss: false, wireframes: true, computerUse: true, integrations: false })
  f.connect('disconnected')
  f.toggle(both)
  expect(f.store.getSnapshot()).toEqual(disabled)
  f.connect('connected')
  f.connect('disconnected')
  f.connect('connected')
  await f.reply(1, both)
  expect(f.store.getSnapshot()).toEqual(disabled)
  f.reads[2]!.reject(new Error('offline'))
  await Promise.resolve()
  expect(f.store.getSnapshot()).toEqual(disabled)
  f.toggle(both)
  expect(f.store.getSnapshot().computerUse).toBe(true)
  stop()
})

test('replacing the desktop or remounting its last subscriber requires a fresh opt-in', async () => {
  const first = fixture()
  const second = fixture()
  const stop = first.store.subscribe(() => {})
  first.toggle(both)
  const stopNext = second.store.subscribe(() => {})
  expect(second.store.getSnapshot()).toEqual(disabled)
  stop()
  expect(first.listeners()).toEqual([0, 0])
  const remounted = desktopExperiments(first.client)
  const stopAgain = remounted.subscribe(() => {})
  expect(first.reads).toHaveLength(2)
  await first.reply(0, both)
  expect(remounted.getSnapshot()).toEqual(disabled)
  await second.reply(0, both)
  expect(remounted.getSnapshot()).toEqual(disabled)
  expect(second.store.getSnapshot().computerUse).toBe(true)
  stopNext()
  stopAgain()
})

test('a plan opened after opt-in reuses the desktop read and ignores other setting changes', async () => {
  const f = fixture()
  const stop = f.store.subscribe(() => {})
  await f.reply(0, both)
  let listings = 0
  const remote = {
    request: async () => {
      listings++
      return { type: 'boss', result: { type: 'files', files: [] } }
    },
    subscribeTaskState: () => () => {},
    subscribeConnectionState(listener: (value: string) => void) {
      listener('connected')
      return () => {}
    },
  } as unknown as WakuClient
  const stopPlan = watchDesktopWireframes(f.client, remote, 'plans/test.md', () => {})
  await Bun.sleep(0)
  expect(f.reads).toHaveLength(1)
  expect(f.listeners()).toEqual([1, 1])
  expect(listings).toBe(1)
  f.toggle({ wireframes_experiment_enabled: true, computer_use_experiment_enabled: false })
  await Bun.sleep(0)
  expect(listings).toBe(1)
  stop()
  expect(f.listeners()).toEqual([1, 1])
  f.toggle({})
  f.toggle(both)
  await Bun.sleep(0)
  expect(listings).toBe(2)
  stopPlan()
  expect(f.listeners()).toEqual([0, 0])
})
