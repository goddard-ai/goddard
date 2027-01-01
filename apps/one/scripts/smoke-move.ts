import { deepEqual, equal, ok, rejects } from 'node:assert/strict'
import { readFile, writeFile } from 'node:fs/promises'
import { join } from 'node:path'
import type { AgentSession, WakuClient } from '@waku/client'
import { applyBranchChoice, inspectBranches } from '../src/branch-choice'
import { saveBase } from '../src/git-base'
import { copyCheckoutForWorktree, moveTaskToWorktree } from '../src/move-task-worktree'
import { newTask, prepareNewTask } from '../src/new-task'
import { switchTaskProject } from '../src/project-switch'
import { addProject } from '../src/projects'
import { PromptDeliveryUncertainError, sendPrompt } from '../src/send-prompt'
import { configurePeer } from './smoke-first-prompt'

async function seedTask(client: WakuClient, repository: string) {
  const project = await addProject(client, repository)
  const { task } = prepareNewTask(newTask(project.id), 'Before moving')
  task.status = 'idle'
  task.turns = task.turns.map(turn => ({ ...turn, status: 'completed' }))
  const saved = await client.request({
    type: 'saveTaskState', projects: [], sessions: [task], liveSessionIds: [task.id], sessionTails: [],
  })
  ok(saved.type === 'taskStateSaved')
  const source = await client.request({ type: 'hydrateSession', sessionId: task.id })
  ok(source.type === 'session' && source.session)
  return { project, task: source.session }
}

async function providerInputs(cwd: string): Promise<string[]> {
  return (await readFile(join(cwd, 'received.jsonl'), 'utf8')).trim().split('\n')
    .map(line => JSON.parse(line))
    .filter(row => row.method === 'turn/start' && !row.params.outputSchema?.properties?.title)
    .map(row => row.params.input[0].text)
}

async function waitForTurn(read: () => Promise<AgentSession>, text: string) {
  const deadline = Date.now() + 15000
  do {
    const current = await read()
    if (current.turns.at(-1)?.status === 'completed' &&
        current.messages.some(row => row.content === text)) return current
    await Bun.sleep(50)
  } while (Date.now() < deadline)
  const last = await read()
  const status = last.turns.at(-1)?.status
  const present = last.messages.some(row => row.content === text)
  throw new Error(`Moved task did not settle (task ${last.status}, turn ${status}, original text present ${present}).`)
}

function interceptPromptAck(client: WakuClient, onAck: () => Promise<void>) {
  return new Proxy(client, {
    get(target, key) {
      if (key !== 'request') return Reflect.get(target, key)
      return async (...args: Parameters<WakuClient['request']>) => {
        const result = await target.request(...args)
        if (args[0].type === 'promptWithConfiguration' && result.type === 'ack')
          await onAck()
        return result
      }
    },
  })
}

export async function checkMovedPrompts(
  directory: string,
  repository: string,
  old: WakuClient,
  switchDaemon: (previous: boolean) => Promise<WakuClient>,
  loseReply: boolean,
  legacyWriter: boolean,
) {
  const { task } = await seedTask(old, repository)
  await writeFile(join(repository, 'notes.txt'), 'untracked')
  if (legacyWriter) {
    // GPUI 0.18.0 predates sidebar intents. Persist the legacy move fields
    // through the original session writer after copying the actual checkout.
    const { path, name } = await copyCheckoutForWorktree(old, repository)
    const updated = await old.request({
      type: 'saveTaskState', projects: [], liveSessionIds: [task.id], sessionTails: [],
      sessions: [{ ...task, workspace: { kind: 'worktree', path, name }, workspace_moved_from: repository }],
    })
    equal(updated.type, 'taskStateSaved')
  } else {
    await moveTaskToWorktree(old, task, repository, () => old.connected)
  }

  equal((await read(old)).workspace_moved_from, repository)
  const branchClient = await switchDaemon(false)
  async function read(owner: WakuClient) {
    const result = await owner.request({ type: 'hydrateSession', sessionId: task.id })
    ok(result.type === 'session' && result.session?.workspace?.kind === 'worktree')
    return result.session
  }
  const catalog = await branchClient.request({ type: 'loadTaskState' })
  ok(catalog.type === 'taskState')
  const row = catalog.sessions.find(entry => entry.id === task.id)
  ok(row?.workspace?.kind === 'worktree')
  const branch = 'after-restart'
  await applyBranchChoice(branchClient, row, row.workspace.path,
    { kind: 'branch', mode: 'create', name: branch }, false, () => branchClient.connected)
  const client = await switchDaemon(false)
  await saveBase(client, row.workspace.path, {
    taskId: row.id, branch, original: row.workspace.baseBranch ?? null, destination: 'main',
  })
  await configurePeer(client, directory, new URL('./fixtures/replacement-peer.py', import.meta.url))
  const moved = await read(client)
  ok(moved.workspace?.kind === 'worktree')
  equal((await inspectBranches(client, moved.workspace.path)).current, branch)
  equal(moved.workspace.branch, branch)
  equal(moved.workspace.baseBranch, 'main')
  const cwd = moved.workspace.path
  equal(moved.workspace_moved_from, repository)
  const first = 'Continue in the new checkout'
  const second = 'Check the next change'
  const transport = loseReply ? interceptPromptAck(client, async () => {
    throw new Error('Dropped move acknowledgement')
  }) : client
  const sent = sendPrompt(transport, moved, first, async () => {})
  if (loseReply) await rejects(sent, PromptDeliveryUncertainError)
  else await sent
  const continued = await waitForTurn(() => read(client), first)
  if (!loseReply) {
    ok(!continued.workspace_moved_from)
    await sendPrompt(client, continued, second, async () => {})
    await waitForTurn(() => read(client), second)
  }
  const expected = loseReply ? [first] : [first, second]
  equal(continued.workspace_moved_from ?? null, loseReply ? repository : null)
  for (const previous of [false, true, false]) {
    const restored = await read(await switchDaemon(previous))
    deepEqual(restored.workspace, moved.workspace)
    // GPUI 0.18.0 omits pending notices on hydration. Check the stored
    // value in One on both sides of a read-only rollback.
    if (!previous || !loseReply)
      equal(restored.workspace_moved_from ?? null, loseReply ? repository : null)
    deepEqual(restored.messages.filter(row => row.role === 'user').map(row => row.content),
      ['Before moving', ...expected])
    for (const path of [cwd, repository])
      equal(await readFile(join(path, 'notes.txt'), 'utf8'), 'untracked')
  }
  const inputs = await providerInputs(cwd)
  equal(inputs.length, expected.length)
  ok(inputs[0]?.includes(repository) && inputs[0].includes(cwd) && inputs[0].endsWith(first))
  if (!loseReply) {
    equal(inputs[1], second)
    return
  }

  const resumed = await switchDaemon(false)
  await sendPrompt(resumed, await read(resumed), second, async () => {})
  const confirmed = await waitForTurn(() => read(resumed), second)
  ok(!confirmed.workspace_moved_from)
  const third = 'Verify the final change'
  await sendPrompt(resumed, confirmed, third, async () => {})
  await waitForTurn(() => read(resumed), third)
  const finalClient = await switchDaemon(false)
  const final = await read(finalClient)
  equal((await inspectBranches(finalClient, cwd)).current, branch)
  deepEqual(final.workspace, moved.workspace)
  ok(!final.workspace_moved_from)
  deepEqual(final.messages.filter(row => row.role === 'user').map(row => row.content),
    ['Before moving', first, second, third])
  const after = await providerInputs(cwd)
  deepEqual(after, [inputs[0], inputs[0].slice(0, -first.length) + second, third])
}

export async function checkProjectSwitchRestart(
  directory: string,
  repository: string,
  destination: string,
  restart: () => Promise<WakuClient>,
  sibling: () => Promise<WakuClient>,
) {
  const original = await restart()
  const { project, task } = await seedTask(original, repository)
  const other = await addProject(original, destination)
  const projects = [project, other]
  async function move(client: WakuClient, session: AgentSession, target: typeof project) {
    const current = () => client.connected
    const option = {
      source: { client, projects, sessions: [session], current, refresh() {} },
      project: target, label: target.name, recent: 0, key: target.id,
    }
    equal(await switchTaskProject(client, session, option, false, current), 'confirm')
    equal(await switchTaskProject(client, session, option, true, current), 'moved')
  }
  async function read(client: WakuClient) {
    const result = await client.request({ type: 'hydrateSession', sessionId: task.id })
    ok(result.type === 'session' && result.session)
    return result.session
  }
  await move(original, task, other)
  const client = await restart()
  await configurePeer(client, directory, new URL('./fixtures/replacement-peer.py', import.meta.url))
  const moved = await read(client)
  equal(moved.project_id, other.id)
  deepEqual(moved.workspace_move, { from: repository, to: destination, projectSwitch: true, crossRepo: true })
  const first = 'Continue after switching projects'
  const second = 'Finish the review'
  await sendPrompt(client, moved, first, async () => {})
  const continued = await waitForTurn(() => read(client), first)
  ok(!continued.workspace_move)
  await sendPrompt(client, continued, second, async () => {})
  await waitForTurn(() => read(client), second)
  const inputs = await providerInputs(destination)
  equal(inputs.length, 2)
  ok(inputs[0]!.includes(repository) && inputs[0]!.includes(destination) &&
    inputs[0]!.includes('different repository') && inputs[0]!.endsWith(first))
  equal(inputs[1], second)
  const reopened = await restart()
  const restored = await read(reopened)
  equal(restored.project_id, other.id)
  ok(!restored.workspace_move)
  deepEqual(restored.messages.filter(row => row.role === 'user').map(row => row.content),
    ['Before moving', first, second])
  equal(restored.messages.filter(row => row.notice?.type === 'status' && row.notice.kind === 'projectSwitched').length, 1)

  // A second desktop can switch the task while the first desktop is still
  // waiting for a reply. Bypass the first desktop's in-process workspace lock.
  await move(reopened, restored, project)
  const returning = await read(reopened)
  const peer = await sibling()
  const third = 'Take another look'
  const delayed = interceptPromptAck(reopened, async () => {
    const latest = await waitForTurn(() => read(peer), third)
    const saved = await peer.request({
      type: 'saveTaskState', projects: [], liveSessionIds: [task.id], sessionTails: [],
      sessions: [{
        ...latest, project_id: other.id, workspace_move: moved.workspace_move,
        messages: [...latest.messages, {
          id: crypto.randomUUID(), role: 'system', content: 'Moved to ' + other.name,
          notice: { type: 'status', kind: 'projectSwitched' },
          created_at: Math.floor(Date.now() / 1000), streaming: false,
        }],
      }],
    })
    equal(saved.type, 'taskStateSaved')
  })
  await sendPrompt(delayed, returning, third, async () => {})
  const returnedInputs = await providerInputs(repository)
  equal(returnedInputs.length, 1)
  ok(returnedInputs[0]?.includes('your working directory is now ' + repository) &&
    returnedInputs[0].includes(destination) && returnedInputs[0].endsWith(third))
  const latestClient = await restart()
  const switchedAgain = await read(latestClient)
  equal(switchedAgain.project_id, other.id)
  deepEqual(switchedAgain.workspace_move, moved.workspace_move)

  await moveTaskToWorktree(latestClient, switchedAgain, destination, () => latestClient.connected)
  const linked = await read(latestClient)
  ok(linked.workspace?.kind === 'worktree')
  const fourth = 'Continue in the linked checkout'
  await sendPrompt(latestClient, linked, fourth, async () => {})
  const settled = await waitForTurn(() => read(latestClient), fourth)
  ok(!settled.workspace_move && !settled.workspace_moved_from)
  const linkedInputs = await providerInputs(linked.workspace.path)
  const finalInput = linkedInputs.at(-1)
  ok(finalInput?.includes('your working directory is now ' + linked.workspace.path) &&
    finalInput.includes('before, ' + repository) && finalInput.includes('different repository') &&
    finalInput.endsWith(fourth))
}
