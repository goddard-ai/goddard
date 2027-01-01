import { deepEqual, equal, ok, rejects } from 'node:assert/strict'
import { readFile, writeFile } from 'node:fs/promises'
import { join } from 'node:path'
import type { WakuClient } from '@waku/client'
import { copyCheckoutForWorktree, moveTaskToWorktree } from '../src/move-task-worktree'
import { newTask, prepareNewTask } from '../src/new-task'
import { addProject } from '../src/projects'
import { PromptDeliveryUncertainError, sendPrompt } from '../src/send-prompt'
import { configurePeer } from './smoke-first-prompt'

export async function checkMovedPrompts(
  directory: string,
  repository: string,
  switchDaemon: (previous: boolean) => Promise<WakuClient>,
  loseReply: boolean,
  legacyWriter: boolean,
) {
  const old = await switchDaemon(true)
  const project = await addProject(old, repository)
  const { task } = prepareNewTask(newTask(project.id), 'Before moving')
  task.status = 'idle'
  task.turns = task.turns.map(turn => ({ ...turn, status: 'completed' }))
  const saved = await old.request({
    type: 'saveTaskState', projects: [], sessions: [task], liveSessionIds: [task.id], sessionTails: [],
  })
  ok(saved.type === 'taskStateSaved')
  const source = await old.request({ type: 'hydrateSession', sessionId: task.id })
  ok(source.type === 'session' && source.session)
  await writeFile(join(repository, 'notes.txt'), 'untracked')
  if (legacyWriter) {
    // GPUI 0.18.0 predates sidebar intents. Persist the legacy move fields
    // through the original session writer after copying the actual checkout.
    const { path, name } = await copyCheckoutForWorktree(old, repository)
    const updated = await old.request({
      type: 'saveTaskState', projects: [], liveSessionIds: [task.id], sessionTails: [],
      sessions: [{ ...source.session, workspace: { kind: 'worktree', path, name }, workspace_moved_from: repository }],
    })
    equal(updated.type, 'taskStateSaved')
  } else {
    await moveTaskToWorktree(old, source.session, repository, () => old.connected)
  }

  equal((await read(old)).workspace_moved_from, repository)
  const client = await switchDaemon(false)
  await configurePeer(client, directory, new URL('./fixtures/replacement-peer.py', import.meta.url))
  async function read(owner: WakuClient) {
    const result = await owner.request({ type: 'hydrateSession', sessionId: task.id })
    ok(result.type === 'session' && result.session?.workspace?.kind === 'worktree')
    return result.session
  }
  const moved = await read(client)
  ok(moved.workspace?.kind === 'worktree')
  const cwd = moved.workspace.path
  equal(moved.workspace_moved_from, repository)
  const first = 'Continue in the new checkout'
  const second = 'Check the next change'
  const transport = loseReply ? new Proxy(client, {
    get(target, key) {
      if (key !== 'request') return Reflect.get(target, key)
      return async (...args: Parameters<WakuClient['request']>) => {
        const result = await target.request(...args)
        if (args[0].type === 'promptWithConfiguration' && result.type === 'ack')
          throw new Error('Dropped move acknowledgement')
        return result
      }
    },
  }) : client
  async function waitForTurn(text: string) {
    const deadline = Date.now() + 15000
    do {
      const current = await read(client)
      if (current.turns.at(-1)?.status === 'completed' &&
          current.messages.some(row => row.content === text)) return current
      await Bun.sleep(50)
    } while (Date.now() < deadline)
    throw new Error('The moved task did not save a completed turn with the original text.')
  }
  const sent = sendPrompt(transport, moved, first, async () => {})
  if (loseReply) await rejects(sent, PromptDeliveryUncertainError)
  else await sent
  const continued = await waitForTurn(first)
  if (!loseReply) {
    ok(!continued.workspace_moved_from)
    await sendPrompt(client, continued, second, async () => {})
    await waitForTurn(second)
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
  const inputs = (await readFile(join(cwd, 'received.jsonl'), 'utf8')).trim().split('\n')
    .map(line => JSON.parse(line))
    .filter(row => row.method === 'turn/start' && !row.params.outputSchema?.properties?.title)
    .map(row => row.params.input[0].text)
  equal(inputs.length, expected.length)
  ok(inputs[0].includes(repository) && inputs[0].includes(cwd) && inputs[0].endsWith(first))
  if (!loseReply) equal(inputs[1], second)
}
