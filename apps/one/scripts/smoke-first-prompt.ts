import { equal, ok, rejects } from 'node:assert/strict'
import { readFile, writeFile } from 'node:fs/promises'
import { join } from 'node:path'
import type { WakuClient } from '@waku/client'
import { createComposerDraftStore } from '../src/composer-draft-store'
import { composerDraftTarget } from '../src/composer-drafts'
import { activateLocalDraft, firstPromptStarted, newTask, prepareNewTask } from '../src/new-task'
import { startRemoteTask } from '../src/remote-new-task'
import { remoteSubmission, type PendingSubmission } from '../src/remote-submission'
import { addProject } from '../src/projects'
import { createQueueSaveJournal } from '../src/queue-save-journal'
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
