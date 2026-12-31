import { equal, ok, rejects } from 'node:assert/strict'
import { readFile, writeFile } from 'node:fs/promises'
import { join } from 'node:path'
import { sessionAcceptsImmediateSteer, type AgentSession, type WakuClient } from '@waku/client'
import { createSteerDeliveryLedger } from '../src/steer-delivery-ledger'
import { repairTaskWorkspace } from '../src/task-workspace-recovery'
import { createFollowUpStore } from '../src/follow-up-store'
import { createComposerDraftStore } from '../src/composer-draft-store'
import { composerDraftTarget } from '../src/composer-drafts'
import { activateLocalDraft, firstPromptStarted, newTask, prepareNewTask } from '../src/new-task'
import { startRemoteTask } from '../src/remote-new-task'
import { remoteSubmission, type PendingSubmission } from '../src/remote-submission'
import { addProject } from '../src/projects'
import { createQueueSaveJournal } from '../src/queue-save-journal'
import { inspectMessageRewind } from '../src/rewind-preflight'
import { createRewindWorkflow, inspectRewindReplacement, rewindMessageVersion } from '../src/rewind-workflow'
import { watchRewindReplacement } from '../src/use-rewind-replacement'
import { PromptDeliveryUncertainError, sendPrompt } from '../src/send-prompt'

export async function configurePeer(
  client: WakuClient,
  directory: string,
  fixture = new URL('../../../crates/waku-runtime-codex/tests/app_server_fixture.py', import.meta.url),
) {
  const binary = join(directory, 'codex')
  await writeFile(binary, await readFile(fixture), { mode: 0o700 })
  const current = await client.request({ type: 'getSettings' })
  ok(current.type === 'settings')
  const configured = await client.request({
    type: 'updateSettings',
    settings: {
      ...current.settings,
      composer_drafts_experiment_enabled: true,
      provider_binary_overrides: { codex: binary },
    },
  })
  equal(configured.type, 'ack')
  return { binary, settings: current.settings }
}

async function verifySinglePrompt(cwd: string, text: string) {
  const requests = (await readFile(join(cwd, 'received.jsonl'), 'utf8')).trim().split('\n')
  // The daemon can also start a structured title request using the same text.
  const starts = requests.map((line) => JSON.parse(line)).filter((row) =>
    row.method === 'turn/start' && !row.params.outputSchema?.properties?.title,
  )
  equal(starts.length, 1)
  equal(starts[0].params.input[0].text, text)
}

export async function checkStoppedQueue(
  client: WakuClient,
  directory: string,
  repository: string,
  storage: Storage,
  reconnect?: () => Promise<WakuClient>,
) {
  const { settings } = await configurePeer(client, directory, new URL('./fixtures/replacement-peer.py', import.meta.url))
  const project = await addProject(client, repository)
  const { task } = prepareNewTask(newTask(project.id), 'Stopped question')
  task.status = 'idle'
  task.turns = task.turns.map(turn => ({ ...turn, status: 'interrupted', interruption: 'you' }))
  const first = { id: crypto.randomUUID(), content: 'Keep parked', created_at: task.created_at }
  const selected = { ...first, id: crypto.randomUUID(), content: 'Wait for legacy steer' }
  const steer = { ...first, id: crypto.randomUUID(), content: 'Steer this turn' }
  task.queued_messages = [first, selected, steer]
  const saved = await client.request({
    type: 'saveTaskState', projects: [], sessions: [task], liveSessionIds: [task.id], sessionTails: [],
  })
  equal(saved.type, 'taskStateSaved')
  const originalStorage = Object.getOwnPropertyDescriptor(globalThis, 'localStorage')
  Object.defineProperty(globalThis, 'localStorage', { value: storage, configurable: true })
  const scope = JSON.stringify(['remote', 'fixture-transport'])
  const identity = reconnect ? { hostId: 'ssh', scope: () => scope } : 'local'
  const openQueue = () => createFollowUpStore(() => {}, async () => {}, async () => {}, identity)
  let queue = openQueue()
  // Lose the reply after the daemon accepts the exact request. The
  // next operation runs on a real replacement SSH connection.
  async function dispatch(kind: 'promptWithConfiguration' | 'steer', send: () => Promise<void>) {
    if (!reconnect) return send()
    let dropped = false
    const owner = client
    const interrupted: Pick<WakuClient, 'connected' | 'subscribe' | 'request'> = {
      get connected() { return owner.connected },
      // Drop live events with the reply. Reconciliation must use the next connection.
      subscribe: () => () => {},
      async request(...args: Parameters<WakuClient['request']>) {
        const response = await owner.request(...args)
        if (args[0].type === kind && response.type === 'ack') {
          dropped = true
          throw new Error('Lost SSH acknowledgement')
        }
        return response
      },
    }
    queue.setClient(interrupted as WakuClient)
    await queue.refresh(task.id)
    await rejects(send, kind === 'steer' ? /delivery could not be confirmed/ : PromptDeliveryUncertainError)
    ok(dropped)
    queue.setClient(null)
    if (kind === 'steer') {
      ok(createSteerDeliveryLedger(scope).has(task.id, steer.id))
      equal(createSteerDeliveryLedger(JSON.stringify(['remote', 'ssh'])).has(task.id, steer.id), false)
    }
    client = await reconnect()
    // Rebuild the queue so only the persisted transport-scoped receipt survives.
    queue = openQueue()
    queue.setClient(client)
    await queue.refresh(task.id)
  }
  queue.setClient(client)
  try {
    await queue.refresh(task.id)
    const message = queue.queues[task.id]?.find(row => row.id === selected.id)
    ok(message && !message.durable)
    await dispatch('promptWithConfiguration', () => queue.steer(task.id, message.id, selected))
    let steered = false
    const deadline = Date.now() + 10000
    while (true) {
      const reply = await client.request({ type: 'hydrateSession', sessionId: task.id })
      ok(reply.type === 'session' && reply.session)
      if (!steered && sessionAcceptsImmediateSteer(reply.session)) {
        await queue.steer(task.id, first.id)
        while (queue.steering[first.id]) {
          if (Date.now() > deadline) throw new Error('The rejected steer stayed in flight.')
          await Bun.sleep(50)
        }
        await queue.refresh(task.id)
        equal(queue.errors[task.id], undefined)
        ok(queue.queues[task.id]?.some(row => row.id === first.id))
        await dispatch('steer', () => queue.steer(task.id, steer.id))
        steered = true
      }
      if (reply.session.turns.at(-1)?.status === 'completed') {
        ok(steered)
        await queue.refresh(task.id)
        equal(queue.errors[task.id], undefined)
        equal(queue.queues[task.id]?.length, 1)
        equal(queue.queues[task.id]?.[0]?.id, first.id)
        if (reconnect) equal(createSteerDeliveryLedger(scope).ids(task.id).size, 0)
        break
      }
      if (Date.now() > deadline) throw new Error('The selected legacy follow-up did not finish.')
      await Bun.sleep(50)
    }
  } finally {
    queue.setClient(null)
    if (originalStorage) Object.defineProperty(globalThis, 'localStorage', originalStorage)
    else Reflect.deleteProperty(globalThis, 'localStorage')
    if (reconnect && client.connected) await client.request({ type: 'updateSettings', settings })
  }
  return async (reader: WakuClient) => {
    const reply = await reader.request({ type: 'hydrateSession', sessionId: task.id })
    ok(reply.type === 'session' && reply.session)
    equal(reply.session.turns.length, 2)
    equal(reply.session.messages.filter(row => row.id === selected.id && row.content === selected.content).length, 1)
    equal(reply.session.messages.filter(row => row.id === steer.id && row.content === steer.content).length, 1)
    equal(reply.session.queued_messages?.length, 1)
    equal(reply.session.queued_messages[0]?.id, first.id)
    await verifySinglePrompt(repository, selected.content)
    const log = await readFile(join(repository, 'received.jsonl'), 'utf8')
    const steers = log.trim().split('\n').map(line => JSON.parse(line)).filter(row => row.method === 'turn/steer')
    equal(steers.length, 2)
    equal(steers[0].params.input[0].text, first.content)
    equal(steers[1].params.input[0].text, steer.content)
  }
}

export async function checkFirstPrompt(
  client: WakuClient,
  directory: string,
  repository: string,
  storage: Storage,
  workspace: 'local' | 'newWorktree',
) {
  const { binary } = await configurePeer(client, directory)
  const project = await addProject(client, repository)
  const draft = newTask(project.id)
  if (workspace === 'newWorktree') draft.workspace = { kind: 'newWorktree', baseBranch: 'main' }
  // The synthetic peer emits a turn start and completion for this input.
  const prepared = { ...prepareNewTask(draft, 'abandon'), expectedProjectPath: project.path }
  const { task, messageId, turnId } = prepared
  const target = composerDraftTarget(task, project.id)
  const journal = () => createQueueSaveJournal('local', storage)
  const drafts = createComposerDraftStore(client, journal())
  await drafts.load()
  drafts.edit(target, prepared.text)
  await drafts.save(target)
  let saves = 0
  let claims = 0
  const interruptedSave = {
    async request(...args: Parameters<WakuClient['request']>) {
      const response = await client.request(...args)
      if (args[0].type === 'saveTaskState' && response.type === 'taskStateSaved') {
        saves++
        throw new Error('Simulated lost task save acknowledgement')
      }
      return response
    },
  } as WakuClient
  const activate = (retry: boolean) => activateLocalDraft(
    interruptedSave, prepared, retry, () => ok(client.connected), () => { claims++ },
  )
  await rejects(activate(false), /lost task save acknowledgement/)
  await activate(true)
  equal(saves, 1)
  equal(claims, 1)
  const initial = await client.request({ type: 'hydrateSession', sessionId: task.id })
  ok(initial.type === 'session' && initial.session)
  const expected = { taskId: task.id, turnId }
  equal(firstPromptStarted(initial.session, project.id, expected, messageId), false)
  let lost = false
  const interrupted = {
    get connected() { return client.connected },
    async request(...args: Parameters<WakuClient['request']>) {
      const [command] = args
      if (command.type === 'start') equal(command.options.binary, binary)
      const response = await client.request(...args)
      if (command.type === 'promptWithConfiguration' && response.type === 'ack') {
        lost = true
        throw new Error('Simulated lost acknowledgement')
      }
      return response
    },
  } as WakuClient
  await rejects(sendPrompt(
    interrupted, task, prepared.text, async () => {}, undefined, prepared, [], false,
    undefined, undefined, undefined, (ids) => drafts.recordFirstPrompt(project.id, ids),
  ), PromptDeliveryUncertainError)
  ok(lost)
  const deadline = Date.now() + 10000
  while (true) {
    const reply = await client.request({ type: 'hydrateSession', sessionId: task.id })
    ok(reply.type === 'session' && reply.session)
    if (firstPromptStarted(reply.session, project.id, expected, messageId) &&
        reply.session.turns[0]?.status === 'completed') break
    if (Date.now() > deadline)
      throw new Error('Provider did not complete the synthetic first turn: ' + reply.session.turns[0]?.status)
    await Bun.sleep(50)
  }
  return async (reader: WakuClient) => {
    const restored = createComposerDraftStore(reader, journal())
    await restored.load()
    const pending = restored.uncertain[target.id]
    ok(pending?.firstTurn)
    equal(pending.messageId, messageId)
    const reply = await reader.request({ type: 'hydrateSession', sessionId: pending.firstTurn.taskId })
    ok(reply.type === 'session' && reply.session)
    ok(firstPromptStarted(reply.session, project.id, pending.firstTurn, pending.messageId))
    equal(reply.session.turns.length, 1)
    equal(reply.session.messages.filter((message) => message.role === 'user').length, 1)
    restored.edit(target, 'Newer draft')
    await restored.resolveUncertain(target, messageId)
    equal(journal().read().size, 0)
    const reloaded = createComposerDraftStore(reader, journal())
    await reloaded.load()
    equal(reloaded.drafts[target.id]?.draft.text, 'Newer draft')
    let cwd = repository
    if (workspace === 'newWorktree') {
      const checkout = reply.session.workspace
      ok(checkout?.kind === 'worktree')
      equal(checkout.path, prepared.materializedWorktree?.workspace.path)
      cwd = checkout.path
    }
    await verifySinglePrompt(cwd, prepared.text)
  }
}

// Lose only the acknowledgement of an accepted replacement, then reopen
// the journal against a restarted daemon. The provider must see one turn.
export async function checkRewindPrompt(
  client: WakuClient,
  directory: string,
  repository: string,
  storage: Storage,
  git: (cwd: string, ...args: string[]) => string,
) {
  const peer = new URL('./fixtures/replacement-peer.py', import.meta.url)
  const { binary } = await configurePeer(client, directory, peer)
  const project = await addProject(client, repository)
  const cwd = join(directory, 'replacement-worktree')
  const branch = 'replacement'
  git(repository, 'worktree', 'add', '-b', branch, cwd, 'main')
  const attachment = {
    path: join(cwd, 'staged.txt'), name: 'staged.txt', mention: 'staged.txt',
    is_dir: false, is_image: false,
  }
  const prepared = prepareNewTask(newTask(project.id), 'Original question', [attachment]).task
  const task: AgentSession = {
    ...prepared,
    status: 'idle',
    turns: prepared.turns.map((turn) => ({ ...turn, status: 'completed' })),
    workspace: { kind: 'worktree', path: cwd, name: branch, branch, baseBranch: 'main' },
  }
  const saved = await client.request({
    type: 'saveTaskState', projects: [], sessions: [task], liveSessionIds: [task.id], sessionTails: [],
  })
  equal(saved.type, 'taskStateSaved')
  const message = task.messages[0]!
  const target = {
    taskId: task.id, messageId: message.id, turnId: task.turns[0]!.id,
    turnCount: 1, historyGeneration: task.history_generation ?? 0, cwd,
  }
  const start = await client.request({
    type: 'workspace',
    operation: {
      type: 'captureTurnStart', cwd, session_id: task.id,
      turn_count: 1, history_generation: target.historyGeneration,
    },
  })
  ok(start.type === 'workspace' && start.result.type === 'ack')
  const file = join(cwd, 'unstaged.txt')
  await writeFile(file, 'unwanted change\n')
  const prompt = 'Review the restored checkout'
  let lost = false
  const interrupted = {
    get connected() { return client.connected },
    async request(...args: Parameters<WakuClient['request']>) {
      const [command] = args
      if (command.type === 'start') equal(command.options.binary, binary)
      const response = await client.request(...args)
      if (command.type === 'rewindReplacementPrompt' && response.type === 'ack') {
        lost = true
        throw new Error('Simulated lost replacement acknowledgement')
      }
      return response
    },
  } as WakuClient
  const flow = createRewindWorkflow(storage, cwd)
  const reviewed = await inspectMessageRewind(client, target)
  equal(rewindMessageVersion(reviewed.message), rewindMessageVersion(message))
  const execute = () => flow.execute(
    client, target, prompt, rewindMessageVersion(reviewed.message),
    async (session, text, attachments, identity, assertReady) => {
      await sendPrompt(interrupted, session, text, async () => {}, undefined, undefined,
        attachments, true, identity, undefined, assertReady)
    },
  )
  const result = await execute()
  ok(lost && result.kind === 'uncertain' && result.phase === 'sending', JSON.stringify(result))
  await rejects(execute(), /already pending/)
  const receipt = flow.pending(task.id)
  ok(receipt?.replacement)
  equal(await inspectRewindReplacement(client, receipt), 'recorded')
  const deadline = Date.now() + 10000
  while (true) {
    const reply = await client.request({ type: 'hydrateSession', sessionId: task.id })
    ok(reply.type === 'session' && reply.session)
    if (reply.session.turns[0]?.id === receipt.replacement.turnId &&
        reply.session.turns[0].status === 'completed') break
    if (Date.now() > deadline)
      throw new Error('Replacement did not complete: ' + reply.session.turns[0]?.status)
    await Bun.sleep(50)
  }

  return async (reader: WakuClient) => {
    const recovery = createRewindWorkflow(storage, cwd)
    const pending = recovery.pending(task.id)
    ok(pending?.replacement)
    const observed = Promise.withResolvers<void>()
    const stop = watchRewindReplacement(reader, recovery, pending, ({ recorded, error }) => {
      if (error) observed.reject(new Error(error))
      if (recorded) observed.resolve()
    })
    const timeout = setTimeout(() => observed.reject(new Error('Replacement was not recognized.')), 5000)
    try {
      await observed.promise
      const reply = await reader.request({ type: 'hydrateSession', sessionId: task.id })
      ok(reply.type === 'session' && reply.session)
      equal(reply.session.turns.length, 1)
      equal(reply.session.turns[0]?.id, pending.replacement.turnId)
      equal(reply.session.messages.filter(row => row.role === 'user').length, 1)
      equal(await readFile(file, 'utf8'), 'original\n')
      const replacement = reply.session.messages.find(row => row.id === pending.replacement?.messageId)
      equal(replacement?.display_content, prompt)
      equal(replacement?.attachments?.[0]?.path, attachment.path)
      await verifySinglePrompt(cwd, prompt + ' @staged.txt')
      recovery.clearAfterInspection(task.id, pending)
      equal(recovery.pending(task.id), null)
    } finally {
      clearTimeout(timeout)
      stop()
    }
  }
}

export async function checkRemoteFirstPrompt(
  client: WakuClient,
  directory: string,
  repository: string,
  storage: Storage,
  reconnect: () => Promise<WakuClient>,
) {
  const { binary, settings } = await configurePeer(client, directory)
  const project = await addProject(client, repository)
  const task = newTask(project.id)
  task.workspace = { kind: 'newWorktree', baseBranch: 'main' }
  const target = composerDraftTarget(task, project.id)
  const drafts = createComposerDraftStore(client)
  await drafts.load()
  drafts.edit(target, 'abandon')
  await drafts.save(target)
  const journal = remoteSubmission(storage, 'ssh', project.id, repository, drafts)
  const version = drafts.drafts[target.id]!.version
  let receipt: PendingSubmission | undefined
  let accepted = false
  const interrupted = {
    get connected() { return client.connected },
    async request(...args: Parameters<WakuClient['request']>) {
      const [command] = args
      if (command.type === 'start') equal(command.options.binary, binary)
      const response = await client.request(...args)
      if (command.type === 'promptWithConfiguration' && response.type === 'ack') {
        accepted = true
        throw new Error('Simulated lost remote acknowledgement')
      }
      return response
    },
  } as WakuClient
  try {
    await rejects(startRemoteTask(
      interrupted, () => client.connected, task, repository, 'abandon', [], undefined,
      (ids) => { receipt = journal.begin(ids, version) },
      (path) => journal.recordWorktree(receipt!, path),
    ), PromptDeliveryUncertainError)
    ok(accepted)
  } finally {
    if (receipt) journal.release(receipt)
  }
  const reader = await reconnect()
  try {
    const restored = createComposerDraftStore(reader)
    await restored.load()
    const recovery = remoteSubmission(storage, 'ssh', project.id, repository, restored)
    const pending = recovery.read()
    ok(pending?.worktreePath)
    equal(pending.taskId, task.id)
    equal(remoteSubmission(storage, 'other', project.id, repository, restored).read(), null)
    const deadline = Date.now() + 10000
    while (await recovery.checkDelivery(pending, reader, () => reader.connected) !== 'confirmed') {
      if (Date.now() > deadline) throw new Error('Remote first prompt did not reach the provider.')
      await Bun.sleep(50)
    }
    restored.edit(target, 'Newer remote draft')
    await recovery.finish(pending, 'confirmed')
    equal(recovery.read(), null)
    const reloaded = createComposerDraftStore(reader)
    await reloaded.load()
    equal(reloaded.drafts[target.id]?.draft.text, 'Newer remote draft')
    const reply = await reader.request({ type: 'hydrateSession', sessionId: task.id })
    ok(reply.type === 'session' && reply.session?.workspace?.kind === 'worktree')
    equal(reply.session.workspace.path, pending.worktreePath)
    equal(reply.session.turns.length, 1)
    equal(reply.session.messages.filter((message) => message.role === 'user').length, 1)
    await verifySinglePrompt(pending.worktreePath, 'abandon')
  } finally {
    await reader.request({ type: 'updateSettings', settings })
  }
}

// Use a real checkpoint ref with a parent and a different file tree. Neither
// the original working directory nor today's HEAD contains the recovered edit.
export async function checkWorkspaceRecovery(
  client: WakuClient,
  directory: string,
  repository: string,
  git: (cwd: string, ...args: string[]) => string,
) {
  await configurePeer(client, directory, new URL('./fixtures/replacement-peer.py', import.meta.url))
  const project = await addProject(client, repository)
  const { task } = prepareNewTask(newTask(project.id), 'Original question')
  task.status = 'idle'
  task.turns = task.turns.map(turn => ({ ...turn, status: 'completed' }))
  task.workspace = { kind: 'newWorktree', baseBranch: 'main' }
  const saved = await client.request({
    type: 'saveTaskState', projects: [], sessions: [task], liveSessionIds: [task.id], sessionTails: [],
  })
  equal(saved.type, 'taskStateSaved')
  const file = 'unstaged.txt'
  const edit = 'only present in the snapshot\n'
  await writeFile(join(repository, file), edit)
  git(repository, 'add', '--', file)
  const tree = git(repository, 'write-tree').trim()
  const snapshot = git(repository, 'commit-tree', tree, '-p', 'HEAD', '-m', 'Task snapshot').trim()
  git(repository, 'update-ref', 'refs/waku/session-' + task.id + '-turn-1', snapshot)
  git(repository, 'restore', '--staged', '--worktree', '--', file)
  const message = { id: crypto.randomUUID(), content: 'Review the recovered checkout', created_at: task.created_at }
  equal((await client.request({
    type: 'setDesktopQueuedPrompt', queuedMessageId: message.id, message,
  }, task.id)).type, 'ack')
  const queue = createFollowUpStore(() => {}, async () => {}, async () => {}, directory)
  queue.setClient(client)
  let cwd: string
  try {
    await queue.refresh(task.id)
    ok(queue.errors[task.id]?.includes('needs to be recovered'), queue.errors[task.id])
    equal(queue.queues[task.id]?.[0]?.id, message.id)
    const prior = await client.request({ type: 'hydrateSession', sessionId: task.id })
    ok(prior.type === 'session' && prior.session)
    await repairTaskWorkspace(client, prior.session, project.path, { restore: true }, () => client.connected)
    const deadline = Date.now() + 15000
    for (;;) {
      const reply = await client.request({ type: 'hydrateSession', sessionId: task.id })
      ok(reply.type === 'session' && reply.session?.workspace?.kind === 'worktree')
      cwd = reply.session.workspace.path
      if (reply.session.turns.length === 2 && reply.session.turns[1]?.status === 'completed') break
      if (Date.now() > deadline) {
        const { turns, queued_messages } = reply.session
        throw new Error(queue.errors[task.id] ??
          `Recovered follow-up did not settle (${turns.length} turns, last ${turns.at(-1)?.status}, ${queued_messages?.length ?? 0} queued).`)
      }
      await Bun.sleep(50)
    }
  } finally {
    queue.setClient(null)
  }
  return async (reader: WakuClient) => {
    const reply = await reader.request({ type: 'hydrateSession', sessionId: task.id })
    ok(reply.type === 'session' && reply.session?.workspace?.kind === 'worktree')
    equal(reply.session.workspace.path, cwd)
    ok(!reply.session.workspace.borrowed)
    ok(cwd !== project.path)
    equal(reply.session.turns.length, 2)
    equal(reply.session.turns[1]?.status, 'completed')
    equal(reply.session.messages.filter(item => item.id === message.id).length, 1)
    equal(reply.session.queued_messages?.length ?? 0, 0)
    equal(await readFile(join(repository, file), 'utf8'), 'original\n')
    equal(await readFile(join(cwd, file), 'utf8'), edit)
    await verifySinglePrompt(cwd, message.content)
  }
}
