import { watchRewindReplacement } from './use-rewind-replacement'
import { actionJournal } from './action-journal'
import { suggestions } from './suggestion-settings'
import { beginGitOperation, pendingGitOperation } from './git-operation'
import { subscribeWorkspaceInvalidation } from './workspace-invalidation'
import { expect, test } from 'bun:test'
import { attachmentPromptToken, type WakuClient } from '@waku/client'
import {
  type PendingRewind,
  createRewindWorkflow,
  inspectRewindReplacement,
  rewindMessageVersion,
  rewindRecoveryNotice,
} from './rewind-workflow'

function fixture() {
  const data = new Map<string, string>()
  const storage: Storage = {
    get length() {
      return data.size
    },
    clear() {
      data.clear()
    },
    getItem(key) {
      return data.get(key) ?? null
    },
    key(index) {
      return [...data.keys()][index] ?? null
    },
    removeItem(key) {
      data.delete(key)
    },
    setItem(key, value) {
      data.set(key, value)
    },
  }
  const task = {
    id: 'task',
    project_id: 'project',
    status: 'idle',
    provider: 'codex',
    provider_cursor: { provider: 'codex', threadId: 'thread' },
    history_generation: 3,
    metadata_revision: 1,
    workspace: { kind: 'worktree', path: '/work' },
    turns: [{ id: 'turn', turn_count: 2, status: 'completed', provider_turn_started: true }],
    messages: [{ id: 'message', turn_id: 'turn', role: 'user' as const, content: 'old', attachments: [], created_at: 0, streaming: false }],
  }
  const target = {
    taskId: 'task',
    messageId: 'message',
    turnId: 'turn',
    turnCount: 2,
    historyGeneration: 3,
    cwd: '/work',
  }
  const calls: string[] = []
  const requests: unknown[] = []
  let rewindFails = false
  let connection: ((state: 'connected' | 'disconnected') => void) | undefined
  const client = {
    subscribeConnectionState(listener: NonNullable<typeof connection>) {
      connection = listener
      return () => { connection = undefined }
    },
    checkedRewindAvailable: true,
    request: async (command: { type: string }) => {
      calls.push(command.type)
      requests.push(command)
      if (command.type === 'hydrateSession') return { type: 'session', session: task }
      if (command.type === 'loadTaskState')
        return { type: 'taskState', sessions: [task], projects: [{ id: 'project', path: '/repo' }] }
      if (command.type === 'workspace')
        return { type: 'workspace', result: { type: 'bool', value: true } }
      if (command.type === 'rewindSessionToMessageChecked') {
        if (rewindFails) throw new Error('connection lost')
        return {
          type: 'sessionRewound',
          session: { ...task, history_generation: 4 },
          cleanupWarning: null,
        }
      }
      throw new Error('Unexpected request')
    },
  } as unknown as WakuClient
  return {
    storage,
    target,
    client,
    calls,
    requests,
    task,
    version: rewindMessageVersion(task.messages[0]!),
    reconnect() {
      connection?.('disconnected')
      connection?.('connected')
    },
    failRewind: () => {
      rewindFails = true
    },
  }
}

test('rewind journals the edited prompt before changing history and clears only after send', async () => {
  const item = fixture()
  const flow = createRewindWorkflow(item.storage, 'daemon')
  const result = await flow.execute(
    item.client,
    item.target,
    'edited',
    item.version,
    async (_session, text) => {
      expect(text).toBe('edited')
      expect(flow.pending('task')?.phase).toBe('sending')
      expect(item.calls.at(-1)).toBe('rewindSessionToMessageChecked')
    },
  )
  expect(result.kind).toBe('complete')
  expect(item.requests.at(-1)).toEqual({
    type: 'rewindSessionToMessageChecked',
    turnCount: 2,
    turnId: 'turn',
    tipTurnId: 'turn',
    historyGeneration: 3,
    metadataRevision: 1,
    provider: 'codex',
    cwd: '/work',
    message: item.task.messages[0],
  })
  expect(flow.pending('task')).toBeNull()
})

test('lost rewind acknowledgement retains the edit and fences another rewind', async () => {
  const item = fixture()
  item.failRewind()
  const flow = createRewindWorkflow(item.storage, 'daemon')
  let sent = false
  expect(
    (
      await flow.execute(item.client, item.target, 'edited', item.version, async () => {
        sent = true
      })
    ).kind,
  ).toBe('uncertain')
  expect(sent).toBe(false)
  expect(flow.pending('task')).toMatchObject({ prompt: 'edited', phase: 'rewinding' })
  await expect(
    flow.execute(item.client, item.target, 'again', item.version, async () => {}),
  ).rejects.toThrow('already pending')
  expect(item.calls.filter((call) => call === 'rewindSessionToMessageChecked')).toHaveLength(1)
})

test('a recovery record cannot be cleared while its draft is being restored', async () => {
  const item = fixture()
  item.failRewind()
  const flow = createRewindWorkflow(item.storage, 'daemon')
  await flow.execute(item.client, item.target, 'edited', item.version, async () => {})
  let release!: () => void
  const waiting = new Promise<void>((resolve) => {
    release = resolve
  })
  const restoring = flow.restore('task', flow.pending('task')!, async () => {
    await waiting
    throw new Error('draft save failed')
  })
  expect(() => flow.clearAfterInspection('task', flow.pending('task')!)).toThrow('still running')
  await expect(flow.restore('task', flow.pending('task')!, async () => {})).rejects.toThrow(
    'still running',
  )
  expect(flow.pending('task')?.prompt).toBe('edited')
  release()
  await expect(restoring).rejects.toThrow('draft save failed')
  expect(flow.pending('task')?.prompt).toBe('edited')
  flow.clearAfterInspection('task', flow.pending('task')!)
  expect(flow.pending('task')).toBeNull()
})

test('an uncertain replacement send retains its journal instead of repeating the rewind', async () => {
  const item = fixture()
  const flow = createRewindWorkflow(item.storage, 'daemon')
  let identity: { turnId: string; messageId: string } | undefined
  const result = await flow.execute(
    item.client,
    item.target,
    'edited',
    item.version,
    async (_session, _text, _attachments, replacement) => {
      identity = replacement
      expect(flow.pending('task')?.replacement).toEqual(replacement)
      throw new Error('send response lost')
    },
  )
  expect(result).toMatchObject({ kind: 'uncertain', phase: 'sending' })
  expect(flow.pending('task')).toMatchObject({ prompt: 'edited', phase: 'sending' })
  const restored = createRewindWorkflow(item.storage, 'daemon').pending('task')!
  expect(restored.replacement).toEqual(identity)
  const observe = (generation: number, turnId: string, role = 'user', content = 'edited') =>
    ({
      request: async () => ({
        type: 'session',
        session: {
          id: 'task',
          history_generation: generation,
          messages: [{ id: identity!.messageId, turn_id: turnId, role, content }],
        },
      }),
    }) as unknown as WakuClient
  expect(await inspectRewindReplacement(observe(4, identity!.turnId), restored)).toBe('recorded')
  expect(await inspectRewindReplacement(observe(5, identity!.turnId), restored)).toBe(
    'not-observed',
  )
  expect(await inspectRewindReplacement(observe(4, 'other'), restored)).toBe('not-observed')
  expect(await inspectRewindReplacement(observe(4, identity!.turnId, 'assistant'), restored)).toBe(
    'not-observed',
  )
  expect(
    await inspectRewindReplacement(observe(4, identity!.turnId, 'user', 'other'), restored),
  ).toBe('not-observed')
  const attachment = {
    path: '/work/file',
    mention: 'file',
    name: 'file',
    is_dir: false,
    is_image: false,
  }
  const withAttachment = { ...restored, attachments: [attachment] }
  const attached = (attachments: typeof withAttachment.attachments) =>
    ({
      request: async () => ({
        type: 'session',
        session: {
          id: 'task',
          history_generation: 4,
          messages: [
            {
              id: identity!.messageId,
              turn_id: identity!.turnId,
              role: 'user',
              content: `edited ${attachmentPromptToken(attachment)}`,
              attachments,
            },
          ],
        },
      }),
    }) as unknown as WakuClient
  expect(await inspectRewindReplacement(attached([attachment]), withAttachment)).toBe('recorded')
  expect(await inspectRewindReplacement(attached([]), withAttachment)).toBe('not-observed')
  expect(item.calls.filter((call) => call === 'rewindSessionToMessageChecked')).toHaveLength(1)
})

test('an uncertain replacement is checked immediately and only the current connection can confirm it', async () => {
  const item = fixture()
  const flow = createRewindWorkflow(item.storage, 'daemon')
  await flow.execute(item.client, item.target, 'edited', item.version, async () => {
    throw new Error('lost reply')
  })
  const pending = flow.pending('task')!
  const { messageId, turnId } = pending.replacement!
  const recorded = {
    type: 'session',
    session: {
      id: 'task',
      history_generation: 4,
      messages: [{ id: messageId, turn_id: turnId, role: 'user', content: 'edited' }],
    },
  }
  let connection!: (state: 'connected' | 'disconnected') => void
  const reads: Array<ReturnType<typeof Promise.withResolvers<unknown>>> = []
  const commands: unknown[] = []
  let stopped = false
  const observer = {
    subscribeConnectionState(listener: typeof connection) {
      connection = listener
      listener('connected')
      return () => { stopped = true }
    },
    request(command: unknown) {
      commands.push(command)
      const read = Promise.withResolvers<unknown>()
      reads.push(read)
      return read.promise
    },
  } as unknown as WakuClient
  const observed: Array<{ recorded: boolean; error?: string }> = []
  const stop = watchRewindReplacement(observer, flow, pending, value => observed.push(value))
  const reconnect = () => {
    connection('disconnected')
    connection('connected')
  }
  expect(commands).toEqual([{ type: 'hydrateSession', sessionId: 'task' }])
  reconnect()
  reads[0]!.resolve(recorded)
  await Bun.sleep(0)
  expect(observed.some(value => value.recorded)).toBe(false)
  reads[1]!.reject(new Error('unavailable'))
  await Bun.sleep(0)
  expect(observed.at(-1)?.error).toBe('unavailable')
  reconnect()
  reads[2]!.resolve(recorded)
  await Bun.sleep(0)
  expect(observed.at(-1)).toEqual({ recorded: true })
  expect(flow.pending('task')).toEqual(pending)
  reconnect()
  flow.clearAfterInspection('task', pending)
  reads[3]!.resolve(recorded)
  await Bun.sleep(0)
  expect(observed.at(-1)).toEqual({ recorded: false })
  stop()
  expect(stopped).toBe(true)
  expect(commands).toEqual(Array(4).fill({ type: 'hydrateSession', sessionId: 'task' }))
})

test('a late replacement is recognized without reconnect, replay, or unbounded polling', async () => {
  const item = fixture()
  const flow = createRewindWorkflow(item.storage, 'daemon')
  await flow.execute(item.client, item.target, 'edited', item.version, async () => {
    throw new Error('lost reply')
  })
  const pending = flow.pending('task')!
  const { messageId, turnId } = pending.replacement!
  const message = { id: messageId, turn_id: turnId, role: 'user', content: 'edited' }
  for (const arrives of [true, false]) {
    const commands: unknown[] = []
    const client = {
      subscribeConnectionState(listener: (state: string) => void) {
        listener('connected')
        return () => {}
      },
      async request(command: unknown) {
        commands.push(command)
        const messages = arrives && commands.length > 1 ? [message] : []
        return { type: 'session', session: { id: 'task', history_generation: 4, messages } }
      },
    } as unknown as WakuClient
    const results: boolean[] = []
    const settled = Promise.withResolvers<void>()
    const stop = watchRewindReplacement(client, flow, pending, result => {
      results.push(result.recorded)
      if (results.length === (arrives ? 3 : 4)) settled.resolve()
    }, [0, 0])
    try {
      await settled.promise
      await Bun.sleep(0)
      expect(results).toEqual(arrives ? [false, false, true] : [false, false, false, false])
      expect(commands).toEqual(Array(arrives ? 2 : 3).fill({ type: 'hydrateSession', sessionId: 'task' }))
      expect(flow.pending('task')).toEqual(pending)
    } finally {
      stop()
    }
  }
})

test('rewind refuses a message changed while the editor was open', async () => {
  const item = fixture()
  const flow = createRewindWorkflow(item.storage, 'daemon')
  item.task.messages[0]!.content = 'changed elsewhere'
  await expect(
    flow.execute(item.client, item.target, 'edited', item.version, async () => {}),
  ).rejects.toThrow('original message changed')
  expect(item.calls).not.toContain('rewindSessionToMessageChecked')
  expect(flow.pending('task')).toBeNull()
})

test('legacy recovery records remain readable and malformed replacement identities fail closed', async () => {
  const item = fixture()
  const key = 'goddard.one.rewind.v1:daemon:task'
  const legacy: PendingRewind = {
    version: 1,
    target: item.target,
    prompt: 'edited',
    attachments: [],
    phase: 'sending',
  }
  item.storage.setItem(key, JSON.stringify(legacy))
  const flow = createRewindWorkflow(item.storage, 'daemon')
  const pending = flow.pending('task')!
  expect(pending).toEqual(legacy)
  expect(await inspectRewindReplacement(item.client, pending)).toBe('not-observed')
  item.storage.setItem(key, JSON.stringify({ ...legacy, replacement: null }))
  expect(() => flow.pending('task')).toThrow('saved rewind state is invalid')
})

test('damaged recovery targets and attachments cannot be restored or replaced', async () => {
  const item = fixture()
  const key = 'goddard.one.rewind.v1:daemon:task'
  const record: PendingRewind = {
    version: 1,
    target: item.target,
    prompt: 'edited',
    attachments: [
      {
        path: '/work/file',
        mention: 'file',
        name: 'file',
        is_dir: false,
        is_image: false,
        blob_reference: 'blob',
      },
    ],
    phase: 'rewound',
  }
  const flow = createRewindWorkflow(item.storage, 'daemon')
  item.storage.setItem(key, JSON.stringify(record))
  expect(flow.pending('task')).toEqual(record)
  const damaged = [
    { ...record, target: { ...record.target, turnCount: -1 } },
    { ...record, target: { ...record.target, historyGeneration: '3' } },
    { ...record, target: { ...record.target, messageId: '' } },
    { ...record, attachments: [null] },
    { ...record, attachments: [{ ...record.attachments[0], is_dir: 'false' }] },
    { ...record, attachments: [{ ...record.attachments[0], blob_reference: 1 }] },
  ]
  for (const value of damaged) {
    item.storage.setItem(key, JSON.stringify(value))
    expect(() => flow.pending('task')).toThrow('saved rewind state is invalid')
    await expect(flow.restore('task', {} as never, async () => {})).rejects.toThrow(
      'saved rewind state is invalid',
    )
    await expect(
      flow.execute(item.client, item.target, 'new', item.version, async () => {}),
    ).rejects.toThrow('saved rewind state is invalid')
  }
  expect(item.calls).toEqual([])
})

test('navigation before rewind dispatch prevents the history change', async () => {
  const item = fixture()
  const flow = createRewindWorkflow(item.storage, 'navigation')
  await expect(
    flow.execute(
      item.client,
      item.target,
      'edited',
      item.version,
      async () => {},
      () => false,
    ),
  ).rejects.toThrow('selected task changed')
  expect(item.calls).not.toContain('rewindSessionToMessageChecked')
  expect(flow.pending('task')).toBeNull()
})

test('navigation after rewind preserves the edit without dispatching the replacement', async () => {
  const item = fixture()
  const flow = createRewindWorkflow(item.storage, 'navigation')
  let sent = false
  const result = await flow.execute(
    item.client,
    item.target,
    'edited',
    item.version,
    async () => {
      sent = true
    },
    () => !item.calls.includes('rewindSessionToMessageChecked'),
  )
  expect(sent).toBe(false)
  expect(result).toMatchObject({ kind: 'uncertain', phase: 'rewound' })
  expect(flow.pending('task')).toMatchObject({ phase: 'rewound', prompt: 'edited' })
})

test('rewind refuses to change history when its recovery record is not saved', async () => {
  const item = fixture()
  item.storage.setItem = () => {}
  const flow = createRewindWorkflow(item.storage, 'daemon')
  await expect(
    flow.execute(item.client, item.target, 'edited', item.version, async () => {}),
  ).rejects.toThrow('verify the saved rewind')
  expect(item.calls).not.toContain('rewindSessionToMessageChecked')
})

test('a competing recovery record is never overwritten after rewind', async () => {
  const item = fixture()
  const original = item.client.request.bind(item.client)
  const competing = 'another record'
  item.client.request = (async (...args: Parameters<WakuClient['request']>) => {
    const result = await original(...args)
    if (args[0].type === 'rewindSessionToMessageChecked')
      item.storage.setItem('goddard.one.rewind.v1:daemon:task', competing)
    return result
  }) as WakuClient['request']
  const flow = createRewindWorkflow(item.storage, 'daemon')
  let sent = false
  const result = await flow.execute(item.client, item.target, 'edited', item.version, async () => {
    sent = true
  })
  expect(result.kind).toBe('uncertain')
  expect(sent).toBe(false)
  expect(item.storage.getItem('goddard.one.rewind.v1:daemon:task')).toBe(competing)
})

test('dismissing an older recovery notice preserves a newer saved edit', async () => {
  const item = fixture()
  item.failRewind()
  const flow = createRewindWorkflow(item.storage, 'daemon')
  await flow.execute(item.client, item.target, 'first', item.version, async () => {})
  const inspected = flow.pending('task')!
  item.storage.setItem(
    'goddard.one.rewind.v1:daemon:task',
    JSON.stringify({ ...inspected, prompt: 'newer' }),
  )
  expect(() => flow.clearAfterInspection('task', inspected)).toThrow('saved rewind changed')
  expect(flow.pending('task')?.prompt).toBe('newer')
})

test('a replaced recovery record is reported during draft restoration', async () => {
  const item = fixture()
  item.failRewind()
  const flow = createRewindWorkflow(item.storage, 'daemon')
  await flow.execute(item.client, item.target, 'first', item.version, async () => {})
  const inspected = flow.pending('task')!
  await expect(
    flow.restore('task', inspected, async () => {
      item.storage.setItem(
        'goddard.one.rewind.v1:daemon:task',
        JSON.stringify({ ...inspected, prompt: 'newer' }),
      )
    }),
  ).rejects.toThrow('changed while restoring')
  expect(flow.pending('task')?.prompt).toBe('newer')
  let applied = false
  await expect(
    flow.restore('task', inspected, async () => {
      applied = true
    }),
  ).rejects.toThrow('changed')
  expect(applied).toBe(false)
})

test('an older daemon never receives a checked rewind request', async () => {
  const item = fixture()
  Object.defineProperty(item.client, 'checkedRewindAvailable', { value: false })
  const flow = createRewindWorkflow(item.storage, 'daemon')
  await expect(
    flow.execute(item.client, item.target, 'edited', item.version, async () => {}),
  ).rejects.toThrow('does not support checked rewind')
  expect(item.calls).toEqual([])
  expect(flow.pending('task')).toBeNull()
})

test('rewind rechecks daemon support after preflight and after history changes', async () => {
  for (const handoff of ['workspace', 'rewindSessionToMessageChecked']) {
    const item = fixture()
    const original = item.client.request.bind(item.client)
    item.client.request = (async (...args: Parameters<WakuClient['request']>) => {
      const result = await original(...args)
      if (args[0].type === handoff)
        Object.defineProperty(item.client, 'checkedRewindAvailable', {
          value: false,
          configurable: true,
        })
      return result
    }) as WakuClient['request']
    const flow = createRewindWorkflow(item.storage, 'daemon')
    let sent = false
    const pending = flow.execute(item.client, item.target, 'edited', item.version, async () => {
      sent = true
    })
    if (handoff === 'workspace') {
      await expect(pending).rejects.toThrow('does not support checked rewind')
      expect(item.calls).not.toContain('rewindSessionToMessageChecked')
    } else {
      expect(await pending).toMatchObject({ kind: 'uncertain', phase: 'rewound' })
      expect(flow.pending('task')).toMatchObject({ phase: 'rewound', prompt: 'edited' })
    }
    expect(sent).toBe(false)
  }
})

test('rewind recovery surfaces the daemon error and distinguishes unsent from uncertain edits', () => {
  const detail = 'Could not restore the worktree. Safety snapshot: refs/waku/safety-fixture'
  expect(rewindRecoveryNotice('rewinding', detail)).toBe(detail)
  expect(rewindRecoveryNotice('rewinding')).toContain('was not sent')
  expect(rewindRecoveryNotice('rewound')).toBe(
    'The task was rewound. The replacement message was not sent.',
  )
  expect(rewindRecoveryNotice('sending')).toContain('may have been sent')
})

test('rewind owns the Git checkout until the reply and refreshes shared views even on reply loss', async () => {
  for (const lost of [false, true]) {
    const f = fixture()
    if (lost) f.failRewind()
    const flow = createRewindWorkflow(f.storage, 'history')
    const checkout = JSON.stringify(['local', '/work'])
    const refreshed: string[] = []
    for (const path of ['/work', '/work/sub', '/other'])
      subscribeWorkspaceInvalidation(f.client, path, () => refreshed.push(path), path)
    const original = f.client.request.bind(f.client)
    let locked = false
    f.client.request = (async (...args: Parameters<WakuClient['request']>) => {
      if (args[0].type === 'rewindSessionToMessageChecked')
        locked = !!pendingGitOperation(checkout)
      return original(...args)
    }) as WakuClient['request']
    const result = await flow.execute(f.client, f.target, 'edit', f.version, async () => {
      expect(refreshed).toEqual(['/work', '/work/sub'])
    })
    expect(locked).toBeTrue()
    expect(result.kind).toBe(lost ? 'uncertain' : 'complete')
    expect(refreshed).toEqual(['/work', '/work/sub'])
    expect(pendingGitOperation(checkout)).toBeUndefined()
  }
})

test('rewind respects remote Git locks and recovery appearing during checkpoint reads', async () => {
  const daemon = JSON.stringify(['remote', 'host', 'project'])
  const checkout = JSON.stringify([daemon, '/work'])
  for (const name of ['busy', 'pending-commit', 'pending-sync', 'legacy-landing', 'reconnect']) {
    const f = fixture()
    const flow = createRewindWorkflow(f.storage, 'transport')
    const finish = name === 'busy' ? beginGitOperation(checkout) : null
    const original = f.client.request.bind(f.client)
    const key = 'goddard.one.' + name + ':' + checkout
    f.client.request = (async (...args: Parameters<WakuClient['request']>) => {
      if (args[0].type === 'workspace') {
        if (name === 'reconnect') f.reconnect()
        else f.storage.setItem(key, 'pending')
      }
      return original(...args)
    }) as WakuClient['request']
    try {
      await expect(flow.execute(f.client, f.target, 'edit', f.version, async () => {},
        () => true, { daemon, remoteScope: 'transport' })).rejects.toThrow()
      expect(f.calls).not.toContain('rewindSessionToMessageChecked')
      expect(flow.pending('task')).toBeNull()
      if (name.startsWith('pending') || name === 'legacy-landing')
        expect(f.storage.getItem(key)).toBe('pending')
    } finally {
      finish?.()
    }
    expect(pendingGitOperation(checkout)).toBeUndefined()
  }
})

test('replacement preflight detects reconnect or new recovery after a confirmed rewind', async () => {
  for (const mode of ['reconnect', 'sync']) {
    const f = fixture()
    const flow = createRewindWorkflow(f.storage, 'history')
    let dispatched = false
    const result = await flow.execute(f.client, f.target, 'edit', f.version,
      async (_session, _text, _attachments, _replacement, assertReady) => {
        assertReady()
        if (mode === 'reconnect') f.reconnect()
        else f.storage.setItem('goddard.one.pending-sync:["local","/work"]', 'new sync')
        assertReady()
        dispatched = true
      })
    expect(dispatched).toBeFalse()
    expect(result).toMatchObject({ kind: 'uncertain', phase: 'sending' })
    expect(flow.pending('task')?.prompt).toBe('edit')
    expect(pendingGitOperation('["local","/work"]')).toBeUndefined()
  }
})

test('only an acknowledged rewind counts even when sending the replacement fails', async () => {
  const enabled = suggestions.state.enabled
  suggestions.state.enabled = true
  try {
    for (const acknowledged of [false, true]) {
      const item = fixture()
      if (!acknowledged) item.failRewind()
      const flow = createRewindWorkflow(item.storage, 'daemon')
      const result = await flow.execute(item.client, item.target, 'edited', item.version, async () => {
        throw new Error('send failed')
      })
      expect(result.kind).toBe('uncertain')
      expect(actionJournal(item.client).recent()).toEqual(acknowledged ? ['revert'] : [])
    }
  } finally {
    suggestions.state.enabled = enabled
  }
})
