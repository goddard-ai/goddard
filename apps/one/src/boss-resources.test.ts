import { expect, test } from 'bun:test'
import type { Reservation, ResourceStatus, Command, WakuClient } from '@waku/client'
import {
  clearable,
  matchesReservation,
  resourceGroups,
  resourceDuration,
  resourceMonitor,
  resourceNames,
} from './boss-resources'

const build = { native_builds: 1, desktop_input: 0, resident_devices: 0, exclusive: [] as string[] }
const held: Reservation = {
  id: 'first',
  task: 'task',
  purpose: 'Compile',
  resources: build,
  holder_pid: 1,
  daemon_pid: 2,
  workload_pid: 3,
  workload_started: 4,
  requested_at: 10,
  granted_at: 11,
  deadline: 40,
  duration_seconds: 34,
  cancelled: false,
  released: false,
}
const pending = { ...held, id: 'second', purpose: 'Package', granted_at: null }
function status(...reservations: Reservation[]): ResourceStatus {
  return {
    reservations,
    policy: { native_builds: 1, desktop_input: 1, resident_devices: 3 },
    external_devices: [],
    observation_errors: [],
    request_id: null,
    borrowed: false,
  }
}

test('resource cards count granted units even during release and omit withdrawn queue entries', () => {
  const device = {
    ...held,
    id: 'phone',
    resources: { ...build, native_builds: 0, resident_devices: 2, exclusive: ['ios:test'] },
  }
  const exclusive = {
    ...held,
    id: 'other',
    resources: { ...build, native_builds: 0, exclusive: ['linux:test'] },
  }
  const releasing = {
    ...held,
    released: true,
    resources: { ...build, native_builds: 2, desktop_input: 1 },
  }
  const result = resourceGroups(
    status(
      releasing,
      device,
      exclusive,
      pending,
      { ...pending, cancelled: true },
      { ...pending, released: true },
    ),
  )
  expect(result.groups.map(({ pool, used, total, blocked }) => [pool, used, total, blocked])).toEqual([
    ['desktop_input', 1, 1, true],
    ['native_builds', 2, 1, true],
    ['resident_devices', 2, 3, false],
  ])
  expect(result.exclusive).toEqual([exclusive])
  expect(result.pending).toEqual([pending])
  expect(result.groups[2]!.holders).toEqual([device])
  expect(resourceNames({ ...device.resources, desktop_input: 1, native_builds: 1 }, 'en')).toBe(
    'Desktop input, Native builds, ios:test',
  )
  expect(resourceNames({ ...device.resources, exclusive: [] }, 'en')).toBe('Resident devices')
  expect([0, 59, 60, 3599, 3600, 7260].map(resourceDuration)).toEqual([
    '0s',
    '59s',
    '1m',
    '59m',
    '1h 0m',
    '2h 1m',
  ])
})

test('only attached running workloads outside admission are eligible and changes invalidate approval', () => {
  expect(clearable(held)).toBe(true)
  for (const row of [
    pending,
    { ...held, admission: {} as NonNullable<Reservation['admission']> },
    { ...held, workload_pid: null },
    { ...held, workload_started: undefined },
  ]) {
    expect(clearable(row)).toBe(false)
  }
  expect(matchesReservation(status({ ...held, duration_seconds: 90 }), held)).toBe(true)
  for (const row of [
    { ...held, task: 'other' },
    { ...held, id: 'other' },
    { ...held, purpose: 'Other' },
    { ...held, workload_pid: 5 },
    { ...held, workload_started: 8 },
    { ...held, granted_at: 30 },
    { ...held, resources: { ...build, native_builds: 2 } },
    { ...held, resources: { ...build, exclusive: ['vm'] } },
  ]) {
    expect(matchesReservation(status(row), held)).toBe(false)
  }
})

function fixture() {
  let tick: (() => void) | undefined
  let current = true
  let time = 0
  const delays: number[] = []
  const calls: Command[] = []
  const replies = Array<ReturnType<typeof Promise.withResolvers<unknown>>>()
  const client = {
    connected: true,
    request(command: Command) {
      calls.push(command)
      const next = Promise.withResolvers<unknown>()
      replies.push(next)
      return next.promise
    },
  } as unknown as WakuClient
  const monitor = resourceMonitor(
    client,
    () => current,
    () => 'en',
    () => time,
    (callback, delay) => {
      delays.push(delay)
      tick = callback
      return () => {
        tick = undefined
      }
    },
  )
  return {
    ...monitor,
    calls,
    delays,
    replace() {
      current = false
    },
    advance(ms = 2000) {
      time += ms
      const run = tick
      tick = undefined
      run?.()
    },
    async reply(index: number, value: ResourceStatus | Error | null) {
      if (value instanceof Error) replies[index]!.reject(value)
      else
        replies[index]!.resolve({
          type: 'boss',
          result: value ? { type: 'resources', status: value } : { type: 'state' },
        })
      await Bun.sleep(0)
    },
  }
}

test('status polling is serial, visible only and ignores a late reply from an earlier visit', async () => {
  const f = fixture()
  expect(f.calls).toHaveLength(0)
  const stop = f.watch()
  f.advance()
  expect(f.calls).toEqual([{ type: 'boss', operation: { type: 'resourceStatus' } }])
  stop()
  const stopAgain = f.watch()
  await f.reply(1, status(held))
  await f.reply(0, status())
  expect(f.state.status?.reservations).toEqual([held])
  expect(f.delays).toEqual([2000])
  stopAgain()
  f.advance()
  await f.clear(held)
  expect(f.calls).toHaveLength(2)
})

test('a changed holder, a failed observation or a replacement host prevents clearing', async () => {
  const f = fixture()
  f.watch()
  await f.reply(0, status(held))
  f.advance()
  await f.reply(1, status({ ...held, workload_pid: 100 }))
  await f.clear(held)
  f.advance()
  await f.reply(2, new Error('offline'))
  expect(f.state.error).toBe('offline')
  expect(f.state.status?.reservations[0]?.workload_pid).toBe(100)
  await f.clear({ ...held, workload_pid: 100 })
  f.advance()
  await f.reply(3, null)
  expect(f.state.error).toBe('Resource status unavailable')
  f.advance()
  await f.reply(4, status(held))
  expect(f.state.error).toBeNull()
  f.replace()
  await f.clear(held)
  expect(f.calls).toHaveLength(5)
})

test('confirmation sends only the selected reservation once and a late poll cannot undo the stop', async () => {
  const f = fixture()
  f.watch()
  await f.reply(0, status(held, pending))
  f.advance()
  const action = f.clear(held)
  await f.clear(held)
  expect(f.calls[2]).toEqual({
    type: 'boss',
    operation: { type: 'clearResourceLock', reservationId: held.id },
  })
  await f.reply(2, status({ ...held, released: true }, pending))
  await action
  await f.reply(1, status())
  expect(f.state.busy).toBe(true)
  expect(f.state.status?.reservations[0]?.released).toBe(true)
  expect(f.state.notice?.type).toBe('stopping')
  await f.clear(held)
  expect(f.calls).toHaveLength(3)
  f.advance()
  await f.reply(3, status({ ...pending, granted_at: 60 }))
  expect(f.state.notice).toEqual({ type: 'handoff', purpose: 'Package' })
  expect(f.state.busy).toBe(false)
})

test('release without a queued successor using the same pool reports only that the lock cleared', async () => {
  const f = fixture()
  f.watch()
  const other = { ...pending, resources: { ...build, native_builds: 0, desktop_input: 1 } }
  await f.reply(0, status(held, other))
  const action = f.clear(held)
  await f.reply(1, status(held, other))
  await action
  f.advance()
  await f.reply(2, status({ ...other, granted_at: 60 }, { ...held, id: 'new' }))
  expect(f.state.notice?.type).toBe('cleared')
})

test('polls skip in-flight writes and a granted reservation warns ten seconds after acknowledgment', async () => {
  const f = fixture()
  f.watch()
  await f.reply(0, status(held))
  const action = f.clear(held)
  f.advance(15000)
  await Bun.sleep(0)
  expect(f.calls).toHaveLength(2)
  await f.reply(1, status(held))
  await action
  f.advance(9999)
  await f.reply(2, status(held))
  expect(f.state.notice?.type).toBe('stopping')
  f.advance(1)
  await f.reply(3, status(held))
  expect(f.state.notice?.type).toBe('still_held')
  expect(f.state.busy).toBe(false)
})

test('failed stops report the daemon error without resending and replaced hosts cannot claim success', async () => {
  for (const replace of [true, false]) {
    const f = fixture()
    f.watch()
    await f.reply(0, status(held))
    const action = f.clear(held)
    if (replace) f.replace()
    await f.reply(1, replace ? status() : new Error('cannot stop'))
    await action
    expect(f.state.notice).toEqual({
      type: 'failed',
      message: replace ? "The boss's daemon is unavailable." : 'cannot stop',
    })
    expect(f.state.busy).toBe(false)
    expect(f.calls).toHaveLength(2)
  }
})
