import { expect, test } from 'bun:test'
import type { LandingJob, LandingQueueSnapshot, WakuClient, WorkspaceOperation } from '@waku/client'
import { gitLandingQueue, landingRows } from './git-landing-queue-state'

function job(id: string, fields: Partial<LandingJob> = {}): LandingJob {
  return {
    id,
    sequence: 1,
    queueId: 'q',
    taskId: id,
    cwd: '/other',
    kind: 'land',
    base: 'dev',
    strategy: 'rebase',
    state: 'queued',
    position: 1,
    result: null,
    ...fields,
  }
}
function snapshot(jobs: LandingJob[], revision = 1, epoch = 'first'): LandingQueueSnapshot {
  return { jobs, revision, epoch, queueId: 'q' }
}
test('repository queue keeps daemon order, excludes terminal jobs, and caps visible rows at eight', () => {
  const data = snapshot([
    job('done', { state: 'finished' }),
    job('first', { state: 'running' }),
    job('gone', { state: 'canceled' }),
    job('submit', { kind: 'submit' }),
    job('fallback', { base: null }),
    ...Array.from({ length: 7 }, (_, i) => job('waiting' + i, { position: i + 3 })),
  ])
  const view = landingRows(
    data,
    [{ id: 'first', title: 'Fix editor' }],
    '/project',
    'en',
    new Set(['waiting0']),
  )
  expect(view.total).toBe(10)
  expect(view.rows).toHaveLength(8)
  expect(view.rows.slice(0, 4)).toEqual([
    { id: 'first', text: 'Fix editor · Landing onto dev…', cancelable: false },
    { id: 'submit', text: 'Employee submission · Queued · next', cancelable: true },
    { id: 'fallback', text: '/project · Queued · next', cancelable: true },
    { id: 'waiting0', text: 'dev · Canceling queued landing…', cancelable: false },
  ])
  expect(view.rows[7]?.text).toBe('dev · Queued · #7')
  expect(landingRows(data, [], '/project', 'ja', new Set()).rows[1]?.text).toBe(
    '従業員の提出 · 待機中 · 次の順番',
  )
})

const flush = () => new Promise((resolve) => setTimeout(resolve, 0))
function setup(available = true) {
  let connect: (phase: string) => void = () => {}
  let event: (id: string, revision: number) => void = () => {}
  const requests: WorkspaceOperation[] = []
  const replies: ((value: unknown) => void)[] = []
  const client = {
    connected: true,
    landingQueueAvailable: available,
    subscribeConnectionState(callback: typeof connect) {
      connect = callback
      connect('connected')
      return () => {
        connect = () => {}
      }
    },
    subscribeLandingQueue(callback: typeof event) {
      event = callback
      return () => {
        event = () => {}
      }
    },
    request({ operation }: { operation: WorkspaceOperation }) {
      requests.push(operation)
      return new Promise((resolve) =>
        replies.push((result) => resolve({ type: 'workspace', result })),
      )
    },
  } as unknown as WakuClient
  const queue = gitLandingQueue(client, '/project', 'task', 'en', () => [])
  const stop = queue.start()
  return {
    queue,
    requests,
    stop,
    notify: (version: number, id = 'q') => event(id, version),
    reconnect: () => {
      connect('disconnected')
      connect('connected')
    },
    respond: async (index: number, data: LandingQueueSnapshot) => {
      replies[index]!({ type: 'landingQueue', snapshot: data })
      await flush()
    },
    reply: async (index: number, result: unknown) => {
      replies[index]!(result)
      await flush()
    },
  }
}

test('polling follows only the bound repository, coalesces changes, and rejects stale revisions and disconnected replies', async () => {
  const f = setup()
  try {
    expect(f.requests).toEqual([{ type: 'landingQueue', cwd: '/project' }])
    await f.respond(0, snapshot([job('a')], 4))
    f.notify(5, 'unrelated')
    f.notify(4)
    expect(f.requests).toHaveLength(1)
    f.notify(5)
    f.notify(6)
    f.notify(7)
    expect(f.requests[1]).toEqual({ type: 'landingSnapshot', queue_id: 'q' })
    await f.respond(1, snapshot([], 2))
    expect(f.queue.state.total).toBe(1)
    expect(f.requests).toHaveLength(3)
    f.reconnect()
    expect(f.queue.state.total).toBe(0)
    await f.respond(3, snapshot([job('new')], 1, 'second'))
    await f.respond(2, snapshot([job('old')], 7))
    expect(f.queue.state.rows[0]?.id).toBe('new')
    f.notify(2)
    f.stop()
    await f.respond(4, snapshot([job('late')], 2, 'second'))
    expect(f.queue.state.total).toBe(0)
  } finally {
    f.stop()
  }
})

test('only visible waiting jobs can be canceled, once, and the daemon decides a race with startup', async () => {
  const f = setup()
  try {
    await f.respond(0, snapshot([job('running', { state: 'running' }), job('waiting')]))
    await f.queue.cancel('running')
    await f.queue.cancel('unknown')
    const cancel = f.queue.cancel('waiting')
    await f.queue.cancel('waiting')
    expect(f.requests.slice(1)).toEqual([{ type: 'cancelQueuedLanding', id: 'waiting' }])
    expect(f.queue.state.rows[1]?.cancelable).toBe(false)
    await f.reply(1, { type: 'landingCanceled', outcome: 'alreadyRunning' })
    await f.respond(2, snapshot([job('waiting', { state: 'running' })], 2))
    await cancel
    await f.queue.cancel('waiting')
    expect(f.requests).toHaveLength(3)
    expect(f.queue.state.rows[0]?.cancelable).toBe(false)
  } finally {
    f.stop()
  }
})
test('a failed read disables cancellation until checkout discovery succeeds, legacy daemons stay idle', async () => {
  const legacy = setup(false)
  legacy.stop()
  expect(legacy.requests).toHaveLength(0)
  const f = setup()
  try {
    await f.respond(0, snapshot([job('a')]))
    f.notify(2)
    await f.reply(1, { type: 'error' })
    expect(f.queue.state.unavailable).toBe(true)
    await f.queue.cancel('a')
    const retry = f.queue.refresh()
    expect(f.requests[2]).toEqual({ type: 'landingQueue', cwd: '/project' })
    await f.respond(2, snapshot([], 3))
    await retry
    expect(f.queue.state.unavailable).toBe(false)
    expect(f.queue.state.total).toBe(0)
  } finally {
    f.stop()
  }
})

test('a refresh started before cancellation cannot re-enable the queued row while reconciliation is pending', async () => {
  const f = setup()
  try {
    await f.respond(0, snapshot([job('a')]))
    f.notify(2)
    const cancel = f.queue.cancel('a')
    await f.reply(2, { type: 'landingCanceled', outcome: 'canceled' })
    await f.respond(1, snapshot([job('a')], 2))
    expect(f.queue.state.rows[0]?.cancelable).toBe(false)
    await f.queue.cancel('a')
    expect(f.requests.filter((op) => op.type === 'cancelQueuedLanding')).toHaveLength(1)
    await f.respond(3, snapshot([job('a', { state: 'canceled' })], 3))
    await cancel
    expect(f.queue.state.total).toBe(0)
  } finally {
    f.stop()
  }
})

test('an inconsistent queue response cannot supply a cancellation target', async () => {
  const f = setup()
  try {
    await f.respond(0, snapshot([job('foreign', { queueId: 'other' })]))
    expect(f.queue.state.unavailable).toBe(true)
    await f.queue.cancel('foreign')
    expect(f.requests).toHaveLength(1)
  } finally {
    f.stop()
  }
})
