import type { AgentSession, Project, WakuClient } from '@waku/client'
import { deepEqual, equal, ok, rejects, throws } from 'node:assert/strict'
import { mkdir, readFile, writeFile } from 'node:fs/promises'
import { join } from 'node:path'
import { createForkRecovery } from '../src/fork-recovery'
import { newTask, prepareNewTask } from '../src/new-task'
import { findRecordedFork, forkResponse } from '../src/response-fork'
import { readWorkspaceReview } from '../src/workspace-review-data'

export async function checkResponseFork(
  client: WakuClient,
  project: Project,
  directory: string,
  git: (cwd: string, ...args: string[]) => string,
  reconnect?: () => Promise<WakuClient>,
) {
  ok(client.checkedResponseForkAvailable && client.responseForkReceiptsAvailable)
  const cwd = join(directory, 'fork-worktree')
  const branch = 'smoke-fork'
  git(project.path, 'worktree', 'add', '-b', branch, cwd, 'main')
  const history = Array.from(
    { length: 4 },
    (_, index) => prepareNewTask(newTask(project.id), 'Question ' + (index + 1)).task,
  )
  const source: AgentSession = {
    ...history[0]!,
    status: 'idle',
    provider: 'codex',
    provider_cursor: { provider: 'codex', threadId: 'native-source' },
    workspace: { kind: 'worktree', path: cwd, name: branch, branch, baseBranch: 'main' },
    turns: history.map((task, index) => ({
      ...task.turns[0]!,
      turn_count: index + 1,
      provider_turn_started: true,
      status: 'completed',
    })),
    messages: history.flatMap((task, index) => [
      task.messages[0]!,
      {
        ...task.messages[0]!,
        id: crypto.randomUUID(),
        role: 'assistant' as const,
        content: 'Answer ' + (index + 1),
      },
    ]),
  }
  const saved = await client.request({
    type: 'saveTaskState',
    projects: [],
    sessions: [source],
    liveSessionIds: [source.id],
    sessionTails: [],
  })
  equal(saved.type, 'taskStateSaved')
  const turn = source.turns[1]!
  const target = {
    turnId: turn.id,
    turnCount: 2,
    historyGeneration: source.history_generation ?? 0,
  }
  const start = await client.request({
    type: 'workspace',
    operation: {
      type: 'captureTurnStart',
      cwd,
      session_id: source.id,
      turn_count: 2,
      history_generation: target.historyGeneration,
    },
  })
  ok(start.type === 'workspace' && start.result.type === 'ack')
  const path = join(cwd, 'unstaged.txt')
  await writeFile(path, 'answer two\n')
  const end = await client.request({
    type: 'workspace',
    operation: {
      type: 'captureTurn',
      cwd,
      session_id: source.id,
      turn_count: 2,
      untouched: false,
      identity: { turn_id: turn.id, history_generation: target.historyGeneration },
    },
  })
  ok(
    end.type === 'workspace' &&
      end.result.type === 'checkpoint' &&
      end.result.checkpoint.status === 'ready',
  )
  const originalRef = end.result.checkpoint.git_ref
  const commit = git(cwd, 'rev-parse', originalRef)
  await writeFile(path, 'later work\n')
  const head = git(cwd, 'rev-parse', 'HEAD')

  // Exercise the real driver and daemon against the same synthetic history as Rust's rewind tests.
  const peer = join(directory, 'fork-peer')
  await mkdir(peer)
  const binary = join(peer, 'codex')
  const fixture = new URL(
    '../../../crates/waku-daemon/src/daemon/tests/fixtures/rewind_peer.py',
    import.meta.url,
  )
  await writeFile(binary, await readFile(fixture), { mode: 0o700 })
  await writeFile(join(peer, 'mode'), reconnect ? 'hold-fork-reply' : 'success')
  const ledger = join(peer, 'ledger.json')
  await writeFile(ledger, JSON.stringify({ sourceTurns: 4, children: [] }))
  const settings = await client.request({ type: 'getSettings' })
  ok(settings.type === 'settings')
  const configured = await client.request({
    type: 'updateSettings',
    settings: {
      ...settings.settings,
      provider_binary_overrides: { ...settings.settings.provider_binary_overrides, codex: binary },
    },
  })
  equal(configured.type, 'ack')
  let operationId = crypto.randomUUID()
  let childId: string
  try {
    const dispatch = (workspace: string, begin = () => operationId) =>
      forkResponse(client, source.id, target, () => true, workspace, begin)
    await rejects(dispatch(project.path), /history or workspace changed/)
    equal(await findRecordedFork(client, source.id, operationId), null)
    if (reconnect) {
      const entries = new Map<string, string>()
      const journal = (scope: string) =>
        createForkRecovery(scope, source.id, false, {
          getItem: (key) => entries.get(key) ?? null,
          setItem: (key, value) => {
            entries.set(key, value)
          },
          removeItem: (key) => {
            entries.delete(key)
          },
        })
      const recovery = journal(directory)
      // The peer signals after committing the native fork but before replying.
      // No elapsed delay can reliably identify this boundary over SSH.
      const pending = dispatch(cwd, () => (operationId = recovery.begin()))
      const disconnected = rejects(pending, /disconnected/)
      try {
        await Promise.race([waitForForkSignal(peer), disconnected])
        equal(recovery.read(), operationId)
        client.disconnect()
        await disconnected
      } finally {
        await writeFile(join(peer, 'release'), '')
      }
      client = await reconnect()
      const resumed = journal(directory)
      equal(journal('another-host').read(), null)
      equal(resumed.read(), operationId)
      throws(() => resumed.begin(), /Check the previous fork/)
      const deadline = Date.now() + 10_000
      let found = await findRecordedFork(client, source.id, operationId)
      while (!found && Date.now() < deadline) {
        await Bun.sleep(50)
        found = await findRecordedFork(client, source.id, operationId)
      }
      ok(found, 'The fork receipt was not available after reconnecting over SSH.')
      childId = found.id
      resumed.clear(operationId)
      equal(entries.size, 0)
    } else {
      const fork = await dispatch(cwd)
      ok(!fork.warning, fork.warning ?? undefined)
      childId = fork.session.id
    }
    await rejects(dispatch(cwd), /already recorded/)
  } finally {
    if (client.connected) {
      const restored = await client.request({ type: 'updateSettings', settings: settings.settings })
      equal(restored.type, 'ack')
    }
  }
  async function verify(observer: WakuClient) {
    const found = await findRecordedFork(observer, source.id, operationId)
    equal(found?.id, childId)
    const loaded = await observer.request({ type: 'hydrateSession', sessionId: childId })
    ok(loaded.type === 'session' && loaded.session)
    const child = loaded.session
    equal(child.turns.length, 2)
    deepEqual(
      child.messages.map((m) => m.content),
      ['Question 1', 'Answer 1', 'Question 2', 'Answer 2'],
    )
    deepEqual(child.provider_cursor, { provider: 'codex', threadId: 'independent-history' })
    ok(child.messages.every((m) => !source.messages.some((original) => original.id === m.id)))
    const copied = child.turns[1]!
    ok(
      copied.id !== turn.id &&
        copied.checkpoint?.git_ref &&
        copied.checkpoint.git_ref !== originalRef,
    )
    equal(git(cwd, 'rev-parse', copied.checkpoint.git_ref), commit)
    equal(git(cwd, 'rev-parse', originalRef), commit)
    const review = await readWorkspaceReview(observer, cwd, {
      lastTurn: { session_id: childId, turn_id: copied.id, turn_count: 2 },
    })
    ok(review.patch.includes('-original\n+answer two\n') && !review.patch.includes('later work'))
    const original = await observer.request({ type: 'hydrateSession', sessionId: source.id })
    ok(original.type === 'session' && original.session)
    deepEqual(
      original.session.messages.map((m) => m.id),
      source.messages.map((m) => m.id),
    )
    deepEqual(original.session.provider_cursor, source.provider_cursor)
    equal(git(cwd, 'rev-parse', 'HEAD'), head)
    equal(await readFile(path, 'utf8'), 'later work\n')
    deepEqual(JSON.parse(await readFile(ledger, 'utf8')), { sourceTurns: 4, children: [2] })
  }
  await verify(client)
  return verify
}

async function waitForForkSignal(peer: string) {
  const deadline = Date.now() + 15_000
  while (!(await Bun.file(join(peer, 'forked')).exists())) {
    if (Date.now() >= deadline) throw new Error('The provider did not reach the fork boundary.')
    await Bun.sleep(20)
  }
}
