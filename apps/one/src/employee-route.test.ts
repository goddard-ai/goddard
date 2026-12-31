import { prepareAnnotationSubmission, type AnnotationSubmission } from './annotation-submission'
import { employeePreviews } from './employee-preview'
import { expect, test } from 'bun:test'
import type { AgentSession, Command, WakuClient } from '@waku/client'
import { employeeControl, sendEmployeePrompt, type EmployeeRoute } from './employee-route'
import { newTask, prepareNewTask } from './new-task'
import { createQueueSaveJournal } from './queue-save-journal'
import { createComposerDraftStore } from './composer-draft-store'
import { createFollowUpStore } from './follow-up-store'

function fixture() {
  const employee = { ...newTask('repo'), id: 'worker', boss_managed: true }
  const boss: AgentSession = { ...newTask('boss'), id: 'live', boss_managed: true }
  const identity = { id: 'face', name: 'Rhea', avatarStyle: 'gaze' as const, avatarSeed: 'seed' }
  const supervisor = { ...identity, id: 'boss', name: 'Avery' }
  const state = {
    sessionId: 'retired',
    identity: supervisor,
    retiredEmployees: [] as { sessionId: string; identity: typeof identity }[],
    employees: [{ sessionId: employee.id, identity }],
    employeePromptControls: { worker: { reason: null as string | null } },
  }
  let losePark = false
  let lost = false
  let opened = 0
  let active = true
  const sends: Command[] = []
  const storage = new Map<string, string>()
  const backing = {
    getItem: (key: string) => storage.get(key) ?? null,
    setItem: (key: string, value: string) => storage.set(key, value),
  } as unknown as Storage
  const journal = createQueueSaveJournal('owner', backing)
  const client = {
    connected: true,
    async request(command: Command, sessionId?: string) {
      switch (command.type) {
        case 'getSettings':
          return { type: 'settings', settings: { boss_experiment_enabled: true } }
        case 'boss':
          if (command.operation.type === 'view')
            return { type: 'boss', result: { type: 'state', state } }
          state.sessionId = boss.id
          return {
            type: 'boss',
            result: { type: 'session', session: boss, project: { id: 'boss', path: '/boss' } },
          }
        case 'hydrateSession':
          return {
            type: 'session',
            session: structuredClone(command.sessionId === employee.id ? employee : boss),
          }
        case 'loadTaskState':
          return { type: 'taskState', projects: [{ id: 'repo', path: '/repo' }] }
        case 'attachSession':
          return { type: 'sessionRuntime', runtimeId: 'runtime' }
        case 'workspace':
          return { type: 'ack' }
        case 'promptWithConfiguration':
          if (sessionId === employee.id) {
            employee.queued_messages = employee.queued_messages?.filter(
              (item) => item.id !== command.messageId,
            )
          } else expect(sessionId).toBe(boss.id)
          sends.push(command)
          return { type: 'ack' }
        case 'saveTaskState':
          if (command.sessions[0]?.id === employee.id) {
            const patch = command.sessions[0]
            employee.queued_messages = [
              ...(patch.detail_loaded === false ? (employee.queued_messages ?? []) : []),
              ...JSON.parse(JSON.stringify(patch.queued_messages ?? [])),
            ]
            if (losePark) {
              losePark = false
              throw new Error('lost park reply')
            }
            return { type: 'taskStateSaved', sessions: [structuredClone(employee)] }
          }
          boss.queued_messages = command.sessions[0]!.queued_messages
          return { type: 'taskStateSaved', sessions: [boss] }
        case 'employeeComposerPrompt':
          expect(sessionId).toBe(employee.id)
          sends.push(command)
          if (lost) {
            lost = false
            throw new Error('lost')
          }
          return { type: 'boss', result: { type: 'saved' } }
        default:
          throw new Error(command.type)
      }
    },
  } as unknown as WakuClient
  const drafts = createComposerDraftStore(client, journal)
  const queue = createFollowUpStore(
    () => {},
    async () => {},
    async () => {},
    'owner',
    undefined,
    journal,
  )
  queue.setClient(client)
  const route: EmployeeRoute = {
    boss: supervisor,
    employee: identity,
    direct: false,
    choose: (direct) => {
      route.direct = direct
    },
    current: () => active,
    queue: async () => queue,
    showBoss: () => {
      opened++
    },
    refresh: () => {},
  }
  return {
    state,
    queue,
    client,
    boss,
    employee,
    route,
    sends,
    opened: () => opened,
    journal,
    drafts,
    backing,
    storage,
    leave() {
      active = false
    },
    losePark() {
      losePark = true
    },
    lose() {
      lost = true
    },
    send: (
      steer = false,
      text = 'review',
      recover?: (id: string) => void,
      annotations?: AnnotationSubmission,
    ) =>
      sendEmployeePrompt(
        client,
        route,
        employee,
        text,
        [],
        steer,
        annotations,
        drafts.recordDirectPrompt,
        recover,
      ),
  }
}

test('employee page sends to the hydrated live Boss by default and journals the destination under the employee draft', async () => {
  const f = fixture()
  const id = await f.send()
  if (!id) throw new Error('Expected a routed receipt')
  expect(f.sends).toMatchObject([
    {
      type: 'promptWithConfiguration',
      messageId: id,
      prompt: 'review [session "Rhea" (task_id: worker)]',
      presentation: { displayContent: 'review' },
      attachments: [{ session_id: 'worker', name: 'Rhea' }],
    },
  ])
  expect(f.opened()).toBe(1)
  const reopened = createQueueSaveJournal('owner', f.backing)
  expect(reopened.read().get('worker')).toEqual({ messageId: id, routedTo: 'live' })
  expect([...f.storage.values()].join('')).not.toContain('review')
  expect(() => reopened.begin('worker', { messageId: 'conflict' })).toThrow()
  reopened.remove('worker', id)
  expect(reopened.read().size).toBe(0)
})

test('busy Boss receives the same context chip in its queue without taking ownership of the employee draft', async () => {
  const f = fixture()
  f.boss.status = 'working'
  const id = await f.send()
  expect(f.boss.queued_messages).toMatchObject([
    { id, display_content: 'review', content: 'review [session "Rhea" (task_id: worker)]' },
  ])
  expect(f.journal.read().get('worker')).toMatchObject({ messageId: id, routedTo: 'live' })
  expect(f.sends).toHaveLength(0)
})

test('explicit employee interaction retries a failed submission by ID and keeps fresh sends distinct', async () => {
  const f = fixture()
  f.route.choose(true)
  f.lose()
  await expect(f.send()).rejects.toThrow('lost')
  await f.send()
  await f.send()
  await f.send(true)
  const ids = f.sends.map(
    (command) => command.type === 'employeeComposerPrompt' && command.submissionId,
  )
  expect(ids[0]).toBe(ids[1])
  expect(ids[2]).not.toBe(ids[1])
  expect(f.sends[3]).toMatchObject({
    type: 'employeeComposerPrompt',
    viewedEmployeeId: 'worker',
    delivery: 'interrupt',
    prompt: 'review',
  })
  expect(f.sends[0]).toMatchObject({ delivery: 'queue' })
  expect(f.opened()).toBe(0)
})

test('blocked, stale, and switched employee visits never fall through to another destination', async () => {
  const f = fixture()
  f.route.choose(true)
  f.state.employeePromptControls.worker.reason = 'Waiting for ownership'
  await expect(f.send()).rejects.toThrow('Waiting for ownership')
  f.state.employees = []
  await expect(f.send()).rejects.toThrow('no longer available')
  f.leave()
  await expect(f.send()).rejects.toThrow('changed')
  expect(f.sends).toHaveLength(0)
})

test('routed recovery checks Boss and clears only the matching employee draft version', async () => {
  const f = fixture()
  await f.drafts.load()
  f.drafts.edit(f.employee, 'review')
  const version = f.drafts.drafts.worker!.version
  const id = await f.send()
  if (!id) throw new Error('Expected a receipt')
  f.drafts.notePendingQueueSave('worker', version)
  expect(f.drafts.uncertain.worker).toMatchObject({
    routedTo: 'live',
    messageId: id,
    draftVersion: version,
  })
  f.drafts.edit(f.employee, 'newer')
  await f.drafts.resolveUncertain(f.employee, id)
  expect(f.drafts.drafts.worker!.draft.text).toBe('newer')
  expect(f.drafts.uncertain.worker).toBeUndefined()
  expect(f.journal.read().size).toBe(0)
})

test('leaving the viewed employee during roster lookup cancels both destinations', async () => {
  for (const direct of [true, false]) {
    const f = fixture()
    f.route.choose(direct)
    const pending = f.send()
    f.leave()
    await expect(pending).rejects.toThrow('conversation changed')
    expect(f.sends).toHaveLength(0)
    expect(f.opened()).toBe(0)
  }
})

test('retired conversations accept direct messages only with an explicit daemon control', async () => {
  const f = fixture()
  f.state.retiredEmployees = f.state.employees.splice(0)
  f.route.choose(true)
  await f.send()
  expect(f.sends[0]?.type).toBe('employeeComposerPrompt')
  Reflect.deleteProperty(f.state.employeePromptControls, 'worker')
  await expect(f.send()).rejects.toThrow('no longer available')
  expect(f.sends).toHaveLength(1)
  f.route.choose(false)
  await f.send()
  expect(f.sends[1]?.type).toBe('promptWithConfiguration')
})

test('workspace takeover supplies missing fields and leaves the Boss route available', async () => {
  const f = fixture()
  const workspace = {
    kind: 'worktree' as const,
    name: 'blue',
    path: '/blue',
    borrowed: false,
    adoptedBy: 'owner',
  }
  f.employee.workspace = workspace
  expect(employeeControl({ reason: 'Retired', successorId: 'current' }, f.employee)).toEqual({
    reason: 'Retired',
    successorId: 'current',
  })
  expect(employeeControl({ reason: 'Retired' }, f.employee)).toEqual({
    reason: 'Retired',
    successorId: 'owner',
  })
  f.route.choose(true)
  await expect(f.send()).rejects.toThrow('taken over')
  f.route.choose(false)
  await f.send()
  expect(f.sends.map((command) => command.type)).toEqual(['promptWithConfiguration'])
})

test('an immediate direct preview shares the RPC identity and vanishes on failure or confirmation', async () => {
  const f = fixture()
  const tracker = employeePreviews(f.client)
  const recover = () => {
    throw new Error('unexpected recovery')
  }
  f.route.choose(true)
  f.lose()
  await expect(f.send(false, 'hello', recover)).rejects.toThrow('lost')
  expect(tracker.state.worker).toBeUndefined()
  await f.send(false, 'hello', recover)
  const message = tracker.state.worker![0]!
  expect(message.display_content).toBe('hello')
  expect(f.sends).toMatchObject([{ submissionId: message.id }, { submissionId: message.id }])
  tracker.observe({ ...f.employee, queued_messages: [message] })
  expect(tracker.state.worker).toBeUndefined()
})

test('queued and resuming employees wait for the daemon before showing a message', async () => {
  const f = fixture()
  f.route.choose(true)
  f.employee.status = 'working'
  await f.send(false, 'queued', () => {})
  expect(employeePreviews(f.client).state.worker).toBeUndefined()
  f.employee.status = 'idle'
  Object.assign(f.state.employeePromptControls.worker, { resumes: true })
  await f.send(false, 'resume', () => {})
  expect(employeePreviews(f.client).state.worker).toBeUndefined()
})

test('explicit employee rejection parks only the original running or cleanly completed turn', async () => {
  for (const mode of ['running', 'completed', 'stopped', 'changed', 'blocked', 'queued', 'lost']) {
    const f = fixture()
    f.route.choose(true)
    f.route.supportsSteer = true
    Object.assign(f.employee, prepareNewTask(f.employee, 'Go').task, { status: 'working' })
    const recovered: string[] = []
    await f.send(true, 'steer me', (id) => recovered.push(id))
    const first = f.sends[0]!
    if (first.type !== 'employeeComposerPrompt') throw new Error('expected direct send')
    const id = first.submissionId
    const tracker = employeePreviews(f.client)
    expect(tracker.lookup('worker', id)?.content).toBe('steer me')
    if (mode === 'completed' || mode === 'stopped') {
      f.employee.status = 'idle'
      f.employee.turns.at(-1)!.status = mode === 'completed' ? 'completed' : 'interrupted'
    }
    if (mode === 'changed') f.employee.turns.at(-1)!.id = 'replacement'
    if (mode === 'blocked') f.state.employeePromptControls.worker.reason = 'Taken over'
    if (mode === 'queued')
      f.employee.queued_messages = [{ id, content: 'steer me', created_at: 20 }]
    if (mode === 'lost') f.lose()
    tracker.reject('another', { submissionId: id })
    tracker.reject('worker', { submissionId: id, hidden: true })
    expect(tracker.lookup('worker', id)).toBeDefined()
    tracker.reject('worker', { submissionId: id })
    tracker.reject('worker', { submissionId: id })
    await Bun.sleep(0)
    expect(tracker.lookup('worker', id)).toBeUndefined()
    if (['running', 'completed', 'lost'].includes(mode)) {
      expect(f.sends).toHaveLength(2)
      const parked = f.sends[1]!
      if (parked.type !== 'employeeComposerPrompt') throw new Error('expected parked message')
      expect(parked).toMatchObject({
        delivery: 'queue',
        prompt: 'steer me',
        viewedEmployeeId: 'worker',
      })
      expect(parked.submissionId).not.toBe(id)
      if (mode === 'lost') {
        expect(recovered).toEqual([parked.submissionId])
        await f.send(false, 'steer me')
        expect(f.sends[2]).toMatchObject({ submissionId: parked.submissionId })
      } else expect(recovered).toEqual([])
    } else {
      expect(f.sends).toHaveLength(1)
      expect(recovered).toEqual(mode === 'queued' || mode === 'stopped' ? [] : [id])
      if (mode === 'stopped') {
        expect(JSON.parse(JSON.stringify(f.queue.queues.worker))).toMatchObject([
          { id, content: 'steer me', display_content: 'steer me', source: 'user', durable: false },
        ])
      }
    }
  }
})

test('a stopped employee follow-up survives hydration until explicit send, edit or removal', async () => {
  for (const action of ['send', 'edit', 'remove', 'blocked', 'failed', 'lostPark']) {
    const f = fixture()
    f.route.choose(true)
    f.route.supportsSteer = true
    Object.assign(f.employee, prepareNewTask(f.employee, 'Go').task, { status: 'working' })
    const recovered: string[] = []
    const attachment = {
      path: '/repo/file',
      name: 'file',
      mention: 'file',
      is_dir: false,
      is_image: false,
    }
    await sendEmployeePrompt(
      f.client,
      f.route,
      f.employee,
      'review',
      [attachment],
      true,
      undefined,
      f.drafts.recordDirectPrompt,
      (id) => recovered.push(id),
    )
    const first = f.sends[0]!
    if (first.type !== 'employeeComposerPrompt') throw new Error('expected direct send')
    const id = first.submissionId
    f.employee.status = action === 'failed' ? 'failed' : 'idle'
    const turn = f.employee.turns.at(-1)!
    turn.status = action === 'failed' ? 'failed' : 'interrupted'
    turn.interruption = 'you'
    if (action === 'lostPark') f.losePark()
    employeePreviews(f.client).reject(f.employee.id, { submissionId: id })
    await Bun.sleep(0)
    await f.queue.refresh(f.employee.id)
    expect(recovered).toEqual([])
    expect(f.sends).toHaveLength(1)
    const parked = JSON.parse(JSON.stringify(f.queue.queues.worker![0]!))
    expect(parked).toMatchObject({
      id,
      display_content: 'review',
      attachments: [attachment],
      durable: false,
    })
    if (action === 'send') {
      await f.queue.steer(f.employee.id, id, parked)
      expect(f.sends[1]).toMatchObject({
        type: 'promptWithConfiguration',
        messageId: id,
        attachments: [attachment],
        presentation: { fromDurableQueue: false, displayContent: 'review' },
      })
    } else if (action === 'blocked') {
      f.state.employeePromptControls.worker.reason = 'Reassigned'
      await expect(f.queue.steer(f.employee.id, id, parked)).rejects.toThrow('Reassigned')
      expect(f.employee.queued_messages).toHaveLength(1)
      await f.queue.remove(f.employee.id, id)
    } else if (action === 'edit') {
      await f.queue.edit(f.employee.id, id, (remove) => remove())
    } else await f.queue.remove(f.employee.id, id)
    expect(f.employee.queued_messages).toEqual([])
    expect(f.sends).toHaveLength(action === 'send' ? 2 : 1)
  }
})

test('employee transcript annotations preserve the quote and destination for direct, Boss and queued delivery', async () => {
  const submission = prepareAnnotationSubmission(
    [
      {
        id: 1,
        message_id: '00000000-0000-0000-0000-000000000009',
        spans: [{ row: 'row', index: 0, start: 0, end: 5, text: 'café first', block_break: false }],
        comment: 'Explain this',
      },
    ],
    'review',
  )
  expect(submission.providerPrefix).toContain('> café')
  const direct = fixture()
  direct.route.choose(true)
  await direct.send(false, 'review', undefined, submission)
  expect(direct.sends[0]).toMatchObject({
    type: 'employeeComposerPrompt',
    viewedEmployeeId: 'worker',
    prompt: submission.providerPrefix + 'review',
  })
  const prompt = submission.providerPrefix + 'review [session "Rhea" (task_id: worker)]'
  const boss = fixture()
  await boss.send(false, 'review', undefined, submission)
  expect(boss.sends[0]).toMatchObject({
    type: 'promptWithConfiguration',
    prompt,
    presentation: { displayContent: submission.bubble },
  })
  const busy = fixture()
  busy.boss.status = 'working'
  await busy.send(false, 'review', undefined, submission)
  expect(busy.boss.queued_messages).toMatchObject([
    { content: prompt, display_content: submission.bubble },
  ])
})
