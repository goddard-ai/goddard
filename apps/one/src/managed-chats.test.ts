import { expect, test } from 'bun:test'
import { snapshot } from 'onyxia/valtio'
import type { Command, DaemonSettings, WakuClient } from '@waku/client'
import {
  archivedEmployee,
  capturesGitCheckpoints,
  managedChats,
  bossLinkTarget,
  managedProject,
  mergeChat,
  openManagedChat,
  canReview,
  counselReviewPrompt,
} from './managed-chats'
import { bossFiles, restoreBossFiles } from './boss-files'
import { newTask } from './new-task'
import { sendLocalComposerPrompt } from './send-prompt'

function fixture(path = '/boss') {
  const task = { ...newTask('home'), boss_managed: true }
  const calls: Command[] = []
  const flags = {
    boss_experiment_enabled: true,
    counsel_experiment_enabled: true,
  } as DaemonSettings
  let settings = (_: DaemonSettings) => {}
  let connection = (_: string) => {}
  const boss = { identity: { id: 'host', name: 'Boss' }, sessionId: 'boss', revision: 1 }
  const advisor = { revision: 1, identity: null, recommendations: [] }
  let current = task.id
  let onView = async () => {}
  const client = {
    connected: true,
    subscribeSettings(fn: typeof settings) {
      settings = fn
      return () => {}
    },
    subscribeConnectionState(fn: typeof connection) {
      connection = fn
      fn('connected')
      return () => {}
    },
    subscribeTaskState() {
      return () => {}
    },
    async request(command: Command) {
      calls.push(command)
      switch (command.type) {
        case 'getSettings':
          return { type: 'settings', settings: { ...flags } }
        case 'hydrateSession':
          return { type: 'session', session: task }
        case 'loadTaskState':
          return { type: 'taskState', projects: [] }
        case 'attachSession':
          return { type: 'sessionRuntime', runtimeId: 'runtime' }
        case 'workspace':
        case 'promptWithConfiguration':
          return { type: 'ack' }
        case 'boss': {
          const op = command.operation
          const counsel = { ...advisor, sessionId: current }
          if (op.type === 'view') {
            await onView()
            return {
              type: 'boss',
              result: {
                type: 'state',
                state: { ...boss, counsel },
              },
            }
          }
          if (op.type === 'counsel' && op.action.type === 'view') {
            if (!flags.counsel_experiment_enabled || !flags.boss_experiment_enabled)
              throw new Error('disabled')
            return { type: 'boss', result: { type: 'counsel', state: counsel } }
          }
          return {
            type: 'boss',
            result: { type: 'session', session: task, project: { id: 'home', path } },
          }
        }
        default:
          throw new Error(command.type)
      }
    },
  } as unknown as WakuClient
  return {
    client,
    task,
    calls,
    flags,
    boss,
    advisor,
    reconnect: () => connection('connected'),
    changed: () => settings({ ...flags }),
    disconnect: () => connection('disconnected'),
    onView(fn: () => Promise<void>) {
      onView = fn
    },
    rotate() {
      current = 'replacement'
    },
    send: (observe = async () => {}) =>
      sendLocalComposerPrompt(
        client,
        task,
        counselReviewPrompt,
        observe,
        [],
        undefined,
        () => {},
        () => {},
        true,
      ),
  }
}

test('managed rows follow both experiment flags without opening chats', async () => {
  const f = fixture()
  f.flags.boss_experiment_enabled = false
  const chats = managedChats(f.client)
  const stop = chats.observe()
  await Bun.sleep(0)
  expect(chats.state.rows).toEqual([])
  expect(chats.state.employeeSearchDays).toBe(0)
  expect(f.calls).toEqual([{ type: 'getSettings' }])
  f.flags.boss_experiment_enabled = true
  f.changed()
  await Bun.sleep(0)
  expect(chats.state.rows.map((row) => row.sessionId)).toEqual(['boss', f.task.id])
  expect(chats.state.employeeSearchDays).toBe(3)
  f.flags.employee_chat_search_days = 0
  f.changed()
  expect(chats.state.employeeSearchDays).toBe(0)
  f.flags.employee_chat_search_days = 7
  f.flags.counsel_experiment_enabled = false
  f.changed()
  expect(chats.state.rows.map((row) => row.role)).toEqual(['boss'])
  await Bun.sleep(0)
  expect(chats.state.panels?.counselId).toBe(f.task.id)
  expect(chats.state.employeeSearchDays).toBe(7)
  f.disconnect()
  expect(chats.state.employeeSearchDays).toBe(0)
  expect(chats.state.rows).toEqual([])
  expect(f.calls.filter((c) => c.type === 'boss').every((c) => c.operation.type === 'view')).toBe(
    true,
  )
  stop?.()
})

test('a stale Boss document cannot reverse a rotation, but a new identity or connection can restart revisions', async () => {
  const f = fixture()
  const chats = managedChats(f.client)
  const rotations: string[][] = []
  const stop = chats.observe((from, to) => rotations.push([from, to]))
  await Bun.sleep(0)
  async function refresh(id: string, revision: number) {
    f.boss.sessionId = id
    f.boss.revision = revision
    chats.refresh()
    await Bun.sleep(0)
    return chats.state.rows[0]?.sessionId
  }
  const panels = snapshot(chats.state).panels!
  panels.tasks.query = 'review'
  expect(await refresh('successor', 3)).toBe('successor')
  expect(await refresh('retired', 2)).toBe('successor')
  expect(chats.state.goals?.sessionId).toBe('successor')
  expect(snapshot(chats.state).panels).toBe(panels)
  expect(chats.state.panels?.tasks.query).toBe('review')
  expect(Object.keys(chats.state.members)).toEqual(['successor'])
  f.boss.identity = { id: 'other', name: 'Other' }
  expect(await refresh('other', 2)).toBe('other')
  const replacement = chats.state.panels!
  expect(replacement.scope).not.toBe(panels.scope)
  expect(replacement.tasks.query).toBe('')
  f.disconnect()
  expect(chats.state.goals).toBeNull()
  expect(chats.state.panels).toBeNull()
  f.boss.sessionId = 'restored'
  f.boss.revision = 1
  f.reconnect()
  await Bun.sleep(0)
  expect(chats.state.rows[0]?.sessionId).toBe('restored')
  expect(chats.state.panels?.scope).not.toBe(replacement.scope)
  expect(rotations).toEqual([['boss', 'successor']])
  stop?.()
})

test('new Boss snapshots preserve newer Counsel decisions across session changes until the roster catches up', async () => {
  const f = fixture()
  const chats = managedChats(f.client)
  const stop = chats.observe()
  await Bun.sleep(0)
  const current = chats.advice.state.current!
  chats.advice.apply({
    ...current,
    revision: 4,
    identity: {
      id: 'advisor',
      name: 'Advisor',
      avatarSeed: 'seed',
      avatarStyle: 'gaze',
    },
  })
  f.rotate()
  f.boss.sessionId = 'next'
  f.boss.revision++
  chats.refresh()
  await Bun.sleep(0)
  expect(chats.state.rows.map((row) => row.sessionId)).toEqual(['next', f.task.id])
  expect(chats.state.members[f.task.id]?.identity.name).toBe('Advisor')
  expect(chats.advice.state.current?.revision).toBe(4)
  f.advisor.revision = 5
  chats.refresh()
  await Bun.sleep(0)
  expect(chats.state.rows[1]?.sessionId).toBe('replacement')
  expect(chats.state.members[f.task.id]).toBeUndefined()
  expect(chats.advice.state.current?.sessionId).toBe('replacement')
  stop?.()
})

test('an old roster cannot revive rows after opt-out', async () => {
  const f = fixture()
  let finish!: () => void
  f.onView(
    () =>
      new Promise<void>((resolve) => {
        finish = resolve
      }),
  )
  const chats = managedChats(f.client)
  const stop = chats.observe()
  await Bun.sleep(0)
  f.flags.boss_experiment_enabled = false
  f.changed()
  finish()
  await Bun.sleep(0)
  expect(chats.state.rows).toEqual([])
  stop?.()
})

test('Counsel opens with the selected model and only while the visit owns navigation', async () => {
  const f = fixture()
  const source = { ...f.task, model: 'my-model' }
  for (const key of ['boss_experiment_enabled', 'counsel_experiment_enabled'] as const) {
    f.flags[key] = false
    expect(await openManagedChat(f.client, 'counsel', source, () => true)).toBeUndefined()
    f.flags[key] = true
  }
  expect(f.calls.every((c) => c.type === 'getSettings')).toBe(true)
  const chat = await openManagedChat(f.client, 'counsel', source, () => true)
  expect(chat?.session.id).toBe(f.task.id)
  expect(f.calls.at(-1)).toEqual({
    type: 'boss',
    operation: {
      type: 'counsel',
      action: {
        type: 'open',
        provider: source.provider,
        model: source.model,
        mode: source.runtime_mode,
      },
    },
  })
  const count = f.calls.length
  expect(
    await openManagedChat(f.client, 'counsel', source, () => f.calls.length === count),
  ).toBeUndefined()
  expect(f.calls.length).toBe(count + 1)
})

test('idle Counsel uses the Rust hidden review prompt and does not start when queued or busy', async () => {
  const f = fixture()
  expect(
    await Bun.file(new URL('../../../crates/waku-protocol/src/counsel.rs', import.meta.url)).text(),
  ).toContain('COUNSEL_REVIEW_PROMPT: &str = ' + JSON.stringify(counselReviewPrompt))
  expect(canReview(f.task)).toBe(true)
  expect(canReview({ ...f.task, status: 'working' })).toBe(false)
  expect(canReview({ ...f.task, boss_managed: false })).toBe(false)
  expect(
    canReview({ ...f.task, queued_messages: [{ id: 'q', content: 'next', created_at: 1 }] }),
  ).toBe(false)
  await f.send()
  expect(f.calls.at(-1)).toMatchObject({
    type: 'promptWithConfiguration',
    prompt: counselReviewPrompt,
    hidden: true,
  })
})

test('a cleared or disabled Counsel cannot receive a late review after attachment', async () => {
  for (const change of ['rotation', 'disabled', 'busy']) {
    const f = fixture()
    await expect(
      f.send(async () => {
        if (change === 'rotation') f.rotate()
        if (change === 'disabled') f.flags.counsel_experiment_enabled = false
        if (change === 'busy') f.task.status = 'working'
      }),
    ).rejects.toThrow()
    expect(f.calls.some((c) => c.type === 'promptWithConfiguration')).toBe(false)
  }
})

test('reopening an existing chat preserves the resident transcript until history changes', () => {
  const { task } = fixture()
  const detail = {
    ...task,
    detail_loaded: true,
    messages: [
      {
        id: 'message',
        role: 'user' as const,
        turn_id: null,
        content: 'hello',
        created_at: 1,
        streaming: false,
      },
    ],
  }
  const summary = { ...task, detail_loaded: false }
  expect(mergeChat([detail], summary)[0]?.messages).toEqual(detail.messages)
  expect(mergeChat([detail], { ...summary, history_generation: 42 })[0]?.messages).toEqual([])
  expect(mergeChat([], summary)).toEqual([summary])
})

test('private workspace lookup survives catalog refresh and rejects a retired Counsel ID', async () => {
  const f = fixture()
  await openManagedChat(f.client, 'counsel', f.task, () => true)
  expect((await managedProject(f.client, f.task, () => true))?.path).toBe('/boss')
  f.rotate()
  expect(await managedProject(f.client, f.task, () => true)).toBeUndefined()
  expect(
    f.calls.filter(
      (c) =>
        c.type === 'boss' && c.operation.type === 'counsel' && c.operation.action.type === 'open',
    ),
  ).toHaveLength(1)
})

test('restored chat resolves its private workspace only for an active managed visit', async () => {
  const f = fixture()
  expect(
    await managedProject(f.client, { ...f.task, boss_managed: false }, () => true),
  ).toBeUndefined()
  expect(await managedProject(f.client, f.task, () => false)).toBeUndefined()
  expect(f.calls).toHaveLength(0)
  await f.send()
  expect(f.calls).toContainEqual(
    expect.objectContaining({
      type: 'workspace',
      operation: expect.objectContaining({ cwd: '/boss' }),
    }),
  )
})

test('clear checks the live role and routes each reset through the owning daemon', async () => {
  for (const role of ['boss', 'counsel'] as const) {
    const f = fixture()
    const sessionId = role === 'boss' ? 'boss' : f.task.id
    const previous = { ...f.task }
    f.onView(async () => {
      f.task.id = 'replacement'
    })
    const result = await openManagedChat(f.client, role, previous, () => true, {
      sessionId,
      current: () => true,
    })
    expect(result?.session.id).toBe('replacement')
    expect(f.calls).toEqual([
      { type: 'getSettings' },
      { type: 'boss', operation: { type: 'view' } },
      {
        type: 'boss',
        operation:
          role === 'boss'
            ? { type: 'clear' }
            : { type: 'counsel', action: { type: 'clear', sessionId } },
      },
    ])
  }
})
test('a rotated conversation, changed draft, or disabled flag cannot dispatch clear', async () => {
  const f = fixture()
  const reset = { sessionId: 'boss', current: () => true }
  await expect(
    openManagedChat(f.client, 'boss', f.task, () => true, { ...reset, sessionId: 'old' }),
  ).rejects.toThrow('changed')
  let unchanged = true
  f.onView(async () => {
    unchanged = false
  })
  expect(
    await openManagedChat(f.client, 'boss', f.task, () => true, {
      ...reset,
      current: () => unchanged,
    }),
  ).toBeUndefined()
  f.flags.boss_experiment_enabled = false
  expect(await openManagedChat(f.client, 'boss', f.task, () => true, reset)).toBeUndefined()
  expect(
    f.calls.every(
      (c) => c.type === 'getSettings' || (c.type === 'boss' && c.operation.type === 'view'),
    ),
  ).toBe(true)
})

test('task links follow only verified Boss successors and handle a catalog ahead of the roster', async () => {
  const f = fixture()
  const chats = managedChats(f.client)
  const stop = chats.observe()
  await Bun.sleep(0)
  const old = { ...f.task, project_id: 'host', id: 'boss', archived_at: 12 }
  const next = { ...old, id: 'next', archived_at: null }
  const live = { ...next, id: 'live' }
  const other = { ...next, id: 'elsewhere', project_id: 'other' }
  const planning = { ...next, id: 'plan', planning: {} as NonNullable<typeof next.planning> }
  const catalog = [old, next, planning, other]
  expect(bossLinkTarget(old, catalog, chats)).toBe(next)
  expect(bossLinkTarget(old, [...catalog, live], chats)).toBe(old)
  expect(bossLinkTarget(next, catalog, chats)).toBe(next)
  expect(bossLinkTarget(planning, catalog, chats)).toBe(planning)
  for (const id of ['next', 'live']) {
    f.boss.sessionId = id
    f.boss.revision++
    chats.refresh()
    await Bun.sleep(0)
  }
  expect(chats.bossTarget('boss')).toBe('live')
  expect(bossLinkTarget(old, catalog, chats)).toBe(old)
  expect(bossLinkTarget(old, [...catalog, live], chats)).toBe(live)
  const unrelated = { ...old, project_id: 'other' }
  expect(bossLinkTarget(unrelated, catalog, chats)).toBe(unrelated)
  f.disconnect()
  expect(chats.bossTarget('boss')).toBe('boss')
  stop?.()
})

test('Boss files reattach only the current private project and release it on disconnect', async () => {
  const f = fixture('/private/workspace')
  f.boss.identity.id = 'home'
  f.boss.sessionId = f.task.id
  f.rotate()
  const chats = managedChats(f.client)
  const stop = chats.observe()
  await Bun.sleep(0)
  const scope = chats.state.panels!.scope
  expect(bossFiles(f.client, 'home', scope)).toBeUndefined()
  expect(await restoreBossFiles(f.client, f.task, 'other', () => true)).toBe(false)
  expect(await restoreBossFiles(f.client, f.task, 'home', () => true)).toBe(true)
  const files = bossFiles(f.client, 'home', scope)!
  expect(files.cwd).toBe('/private/files')
  expect(files.editor).toMatchObject({ taskId: scope, privateTask: true })
  expect(bossFiles(f.client, 'other', scope)).toBeUndefined()
  expect(bossFiles(fixture().client, 'home', scope)).toBeUndefined()
  f.disconnect()
  expect(bossFiles(f.client, 'home', scope)).toBeUndefined()
  stop?.()
})

test('a Counsel workspace and a late Boss lookup cannot supply a file search root', async () => {
  const f = fixture('/private/workspace')
  await openManagedChat(f.client, 'counsel', f.task, () => true)
  expect(bossFiles(f.client, 'home', 'scope')).toBeUndefined()
  expect(await restoreBossFiles(f.client, f.task, 'home', () => true)).toBe(false)
  f.boss.sessionId = f.task.id
  f.rotate()
  let active = true
  f.onView(async () => {
    active = false
  })
  expect(await restoreBossFiles(f.client, f.task, 'home', () => active)).toBe(false)
  expect(bossFiles(f.client, 'home', 'scope')).toBeUndefined()
})

test('the archived employee badge survives roster retirement but excludes Boss chats and plans', () => {
  const employee = { ...newTask('repo'), archived_at: 1, boss_managed: true }
  expect(archivedEmployee(employee, 'boss')).toBe(true)
  expect(archivedEmployee(employee, undefined)).toBe(false)
  expect(archivedEmployee({ ...employee, archived_at: null }, 'boss')).toBe(false)
  expect(archivedEmployee({ ...employee, boss_managed: false }, 'boss')).toBe(false)
  expect(archivedEmployee({ ...employee, project_id: 'boss' }, 'boss')).toBe(false)
  expect(archivedEmployee({ ...employee, planning: {} as NonNullable<typeof employee.planning> }, 'boss')).toBe(false)
})

test('only the current Boss session on its own daemon skips managed chat checkpoints', async () => {
  const f = fixture()
  const chats = managedChats(f.client)
  const stop = chats.observe()
  try {
    await Bun.sleep(0)
    const boss = { ...f.task, id: f.boss.sessionId }
    expect(capturesGitCheckpoints(f.client, boss)).toBe(false)
    expect(capturesGitCheckpoints(fixture().client, boss)).toBe(true)
    expect(capturesGitCheckpoints(f.client, f.task)).toBe(true)
    expect(capturesGitCheckpoints(f.client, { ...f.task, id: 'employee' })).toBe(true)
    f.boss.sessionId = 'successor'
    f.boss.revision++
    chats.refresh()
    await Bun.sleep(0)
    expect(capturesGitCheckpoints(f.client, boss)).toBe(true)
    expect(capturesGitCheckpoints(f.client, { ...boss, id: 'successor' })).toBe(false)
    f.disconnect()
    expect(capturesGitCheckpoints(f.client, { ...boss, id: 'successor' })).toBe(true)
  } finally {
    stop?.()
  }
})
