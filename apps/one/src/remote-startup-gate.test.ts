import { expect, test } from 'bun:test'
import { createRemoteStartupGate } from './remote-startup-gate'

function deferred() {
  let resolve!: () => void
  let reject!: (error: Error) => void
  const promise = new Promise<void>((done, fail) => {
    resolve = done
    reject = fail
  })
  return { promise, resolve, reject }
}
const tick = () => new Promise((resolve) => setTimeout(resolve, 0))

test('a replacement mount waits for the old remote transports to close', async () => {
  const gate = createRemoteStartupGate()
  const cleanup = deferred()
  const events: string[] = []
  const unmount = gate.mount(
    async () => ({
      stop: async () => {
        events.push('stopping')
        await cleanup.promise
        events.push('stopped')
      },
    }),
    () => events.push('error'),
  )
  await tick()
  unmount()
  const unmountNext = gate.mount(
    async () => {
      events.push('started next')
      return { stop() {} }
    },
    () => events.push('error'),
  )
  await tick()
  expect(events).toEqual(['stopping'])
  cleanup.resolve()
  await tick()
  expect(events).toEqual(['stopping', 'stopped', 'started next'])
  unmountNext()
})

test('an unmounted waiting shell never starts remote connections', async () => {
  const gate = createRemoteStartupGate()
  const cleanup = deferred()
  let started = false
  const first = gate.mount(
    async () => ({ stop: () => cleanup.promise }),
    () => {},
  )
  await tick()
  first()
  const second = gate.mount(
    async () => {
      started = true
      return { stop() {} }
    },
    () => {},
  )
  second()
  cleanup.resolve()
  await tick()
  expect(started).toBe(false)
})

test('unconfirmed cleanup blocks replacement transports and reports an error', async () => {
  const gate = createRemoteStartupGate()
  const cleanup = deferred()
  let started = false
  let errors = 0
  const first = gate.mount(
    async () => ({ stop: () => cleanup.promise }),
    () => {},
  )
  await tick()
  first()
  const second = gate.mount(
    async () => {
      started = true
      return { stop() {} }
    },
    () => errors++,
  )
  cleanup.reject(new Error('sensitive transport output'))
  await tick()
  expect(started).toBe(false)
  expect(errors).toBe(1)
  second()
})
