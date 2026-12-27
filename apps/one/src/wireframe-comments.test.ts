import { test, expect } from 'bun:test'
import type {
  WakuClient,
  WireframeCommentThread as Thread,
  WireframeCommentOperation as Operation,
} from '@waku/client'
import { watchWireframeComments, commentMutation } from './wireframe-comments'

const thread: Thread = {
  id: 'thread',
  screen: 'tasks',
  anchor: 'list',
  label: 'Task list',
  revision: 'original',
  resolved: false,
  unread: true,
  messages: [
    {
      id: 'first',
      authorId: 'agent:one',
      authorLabel: 'Agent',
      createdAt: 1,
      body: 'Keep this\r\n<literal>\n',
    },
  ],
}
const model = {
  id: 'doc',
  revision: 'current',
  name: 'Design',
  untrustedSource: '',
  screens: [
    {
      id: 'tasks',
      name: 'Tasks',
      width: 400,
      height: 600,
      anchors: [{ id: 'list', label: 'Task list' }],
    },
  ],
}
const path = 'plans/doc.wireframe.html'
const add = {
  type: 'add',
  screen: 'tasks',
  anchor: 'list',
  body: 'Please edit',
  key: 'retry',
} as const

function fixture() {
  const calls: { session: string; command: { operation: Operation } }[] = []
  const responses: ((result: unknown) => void)[] = []
  const published: { items: Thread[]; key: string | null }[] = []
  const staged: { text: string; focus: boolean }[] = []
  const errors: string[] = []
  let change!: (session: string, id: string) => void
  let connect!: (state: string) => void
  const client = {
    request(command: { operation: Operation }, session: string) {
      calls.push({ command, session })
      return new Promise((resolve) => responses.push(resolve))
    },
    subscribeWireframeComments(callback: typeof change) {
      change = callback
      return () => {}
    },
    subscribeConnectionState(callback: typeof connect) {
      connect = callback
      callback('connected')
      return () => {}
    },
  } as unknown as WakuClient
  let target = {
    focus() {},
    async stage(text: string, focus: boolean) {
      staged.push({ text, focus })
    },
  }
  const watch = watchWireframeComments(
    { client, path, session: 'task', model },
    {
      async publish(items, key) {
        published.push({ items, key })
      },
      feedback: () => target,
      error(message) {
        errors.push(message)
      },
    },
  )
  return {
    watch,
    replaceTarget() {
      target = {
        focus() {},
        async stage() {
          throw new Error('Wrong owner')
        },
      }
    },
    calls,
    change,
    connect,
    published,
    staged,
    errors,
    async reply(items: Thread[] = [thread], nextOffset: number | null = null, document = 'doc') {
      responses.shift()!({
        type: 'wireframeComments',
        page: { threads: items, document, path, nextOffset, revision: 'current' },
      })
      await Bun.sleep(0)
    },
  }
}

test('discussion reads all pages for the current task, then mutations before coalesced notifications', async () => {
  const f = fixture()
  expect(f.calls[0]).toEqual({
    session: 'task',
    command: {
      type: 'wireframeComments',
      path,
      document: 'doc',
      revision: 'current',
      operation: { type: 'list', offset: 0 },
    },
  })
  f.change('task', 'doc')
  f.change('task', 'doc')
  f.watch.mutate(add)
  await f.reply([thread], 1)
  expect(f.published).toHaveLength(0)
  expect(f.calls[1].command.operation).toEqual({ type: 'list', offset: 1 })
  await f.reply([{ ...thread, id: 'second' }])
  expect(f.published[0].items.map((item) => item.id)).toEqual(['thread', 'second'])
  expect(f.calls[2].command.operation).toEqual(add)
  expect(f.staged).toHaveLength(0)
  await f.reply()
  expect(f.published[1].key).toBe('retry')
  expect(f.staged[0]).toEqual({
    text: 'Wireframe feedback: plans/doc.wireframe.html\nDocument: doc\nPreview revision: current\nScreen: tasks\nAnchor: list\n\nUser:\n> Please edit\n',
    focus: false,
  })
  await f.reply()
  f.change('other', 'doc')
  f.change('task', 'other')
  expect(f.calls).toHaveLength(4)
  f.watch.stop()
})

test('reply stages only the saved note, explicit staging quotes the entire displayed thread', async () => {
  const f = fixture()
  await f.reply()
  f.watch.mutate({ type: 'reply', thread: 'thread', key: 'key', body: 'One\nTwo' })
  await f.reply()
  expect(f.staged[0].text).toContain('Thread: thread (Task list)\n\nUser:\n> One\n> Two\n')
  expect(f.staged[0].text).not.toContain('Keep this')
  f.watch.stage('thread')
  expect(f.staged[1].text).toContain(
    'Creation revision: original\n\nAgent (message first):\n> Keep this\n> <literal>\n',
  )
  expect(f.staged[1].focus).toBe(true)
  f.watch.mutate({ type: 'read', thread: 'thread', message: 'first' })
  f.watch.mutate({ type: 'resolve', thread: 'thread', resolved: true })
  await f.reply()
  await f.reply()
  expect(f.staged).toHaveLength(2)
  f.watch.stop()
})

test('reconnect and disposal discard stale replies and never replay uncertain saves', async () => {
  const f = fixture()
  await f.reply()
  f.watch.mutate(add)
  f.watch.mutate({ type: 'resolve', thread: 'thread', resolved: true })
  f.connect('disconnected')
  f.connect('connected')
  await f.reply()
  expect(f.calls.map((item) => item.command.operation.type)).toEqual(['list', 'add', 'list'])
  expect(f.errors).toHaveLength(1)
  expect(f.staged).toHaveLength(0)
  f.watch.stop()
  await f.reply()
  expect(f.published).toHaveLength(1)
})

test('wrong-document responses and nonadvancing pages cannot acknowledge a save', async () => {
  const f = fixture()
  await f.reply([thread], 0)
  f.watch.mutate(add)
  await f.reply([], null, 'other')
  expect(f.errors).toHaveLength(2)
  expect(f.published).toHaveLength(0)
  expect(f.staged).toHaveLength(0)
  f.watch.stop()
})

test('bridge limits operations to current screens, anchors, threads and message IDs', () => {
  const parse = (message: Record<string, unknown>) => commentMutation(message, model, [thread])
  expect(parse({ ...add, path: 'other', document: 'other' })).toEqual(add)
  expect(parse({ ...add, anchor: null })).toEqual({ ...add, anchor: null })
  expect(parse({ type: 'read', thread: 'thread', message: 'first' })).toMatchObject({
    type: 'read',
  })
  expect(parse({ type: 'resolve', thread: 'thread', resolved: false })).toMatchObject({
    resolved: false,
  })
  for (const event of [
    { ...add, screen: 'other' },
    { ...add, anchor: 'gone' },
    { ...add, body: ' ' },
    { type: 'read', thread: 'thread', message: 'other' },
    { type: 'resolve', thread: 'other', resolved: true },
    { type: 'reply', thread: 'other', body: 'x', key: 'y' },
    { type: 'list', offset: 1 },
  ])
    expect(parse(event)).toBeNull()
})

test('a closed preview finishes an acknowledged note only for its captured draft', async () => {
  const f = fixture()
  await f.reply()
  f.watch.mutate(add)
  f.replaceTarget()
  f.watch.stop()
  await f.reply([thread], 1)
  expect(f.staged).toHaveLength(1)
  expect(f.staged[0].text).toContain('> Please edit')
  expect(f.staged[0].focus).toBe(false)
  expect(f.published).toHaveLength(1)
  expect(f.calls).toHaveLength(2)
  expect(f.errors).toEqual([])
})

test('queued replies keep their originating draft and stage once across paginated results', async () => {
  const f = fixture()
  await f.reply()
  f.change('task', 'doc')
  f.watch.mutate({ type: 'reply', thread: thread.id, body: 'Reply', key: 'reply' })
  f.replaceTarget()
  await f.reply()
  await f.reply([thread], 1)
  expect(f.staged).toHaveLength(1)
  expect(f.staged[0].text).toContain('Thread: thread (Task list)')
  await f.reply([{ ...thread, id: 'second' }])
  expect(f.staged).toHaveLength(1)
  expect(f.published.at(-1)?.key).toBe('reply')
  f.watch.stop()
})

test('an invalid mutation page does not attach a note after navigation', async () => {
  const f = fixture()
  await f.reply()
  f.watch.mutate(add)
  f.watch.stop()
  await f.reply([thread], 0)
  expect(f.staged).toEqual([])
  expect(f.errors).toEqual([])
})
