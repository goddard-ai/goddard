import { subscribeWorkspaceInvalidation } from '../src/workspace-invalidation'
import { beginGitOperation, pendingGitOperation } from '../src/git-operation'
import { loadComposerDrafts, type AgentSession, type Project, type WakuClient } from '@waku/client'
import { deepEqual, equal, ok, rejects, throws } from 'node:assert/strict'
import { mkdir, readFile, writeFile } from 'node:fs/promises'
import { join } from 'node:path'
import { createComposerDraftStore } from '../src/composer-draft-store'
import { restoreRewindDraft } from '../src/restore-rewind-draft'
import {
  createRewindWorkflow,
  inspectRewindReplacement,
  rewindMessageVersion,
} from '../src/rewind-workflow'
import { createForkRecovery } from '../src/fork-recovery'
import { newTask, prepareNewTask } from '../src/new-task'
import { findRecordedFork, forkResponse } from '../src/response-fork'
import { readLatestReviewTurn, readWorkspaceReview } from '../src/workspace-review-data'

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
  // The third prompt will be rewound. Only its recovered draft should
  // retain this attachment after the source and sibling histories diverge.
  const question = source.messages[4]!
  question.display_content = question.content
  question.content += ' @staged.txt'
  question.attachments = [{
    path: join(cwd, 'staged.txt'),
    name: 'staged.txt',
    mention: 'staged.txt',
    is_dir: false,
    is_image: false,
  }]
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
    // The parent has two later turns without checkpoints. Last turn should
    // find the retained checkpoint there and the independent copy in the fork.
    const parentSource = await readLatestReviewTurn(observer, source.id)
    const forkSource = await readLatestReviewTurn(observer, childId)
    ok(parentSource && forkSource)
    deepEqual(parentSource.lastTurn, { session_id: source.id, turn_id: turn.id, turn_count: 2 })
    deepEqual(forkSource.lastTurn, { session_id: childId, turn_id: copied.id, turn_count: 2 })
    const review = await readWorkspaceReview(observer, cwd, forkSource)
    const parentReview = await readWorkspaceReview(observer, cwd, parentSource)
    equal(parentReview.patch, review.patch)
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
  return async (observer: WakuClient) => {
    await verify(observer)
    const current = await observer.request({ type: 'getSettings' })
    ok(current.type === 'settings')
    const enabled = await observer.request({
      type: 'updateSettings',
      settings: {
        ...current.settings,
        composer_drafts_experiment_enabled: true,
        provider_binary_overrides: { ...current.settings.provider_binary_overrides, codex: binary },
      },
    })
    equal(enabled.type, 'ack')
    try {
      const checkRecovered = await checkProviderRewind(observer, source, project.path, cwd, peer, () =>
        verify(observer),
      )
      async function verifyHistories(reader: WakuClient) {
        await checkRecovered(reader)
        if (reader.responseForkReceiptsAvailable)
          equal((await findRecordedFork(reader, source.id, operationId))?.id, childId)
        const child = await reader.request({ type: 'hydrateSession', sessionId: childId })
        ok(child.type === 'session' && child.session)
        deepEqual(child.session.provider_cursor, {
          provider: 'codex',
          threadId: 'independent-history',
        })
        equal(git(cwd, 'rev-parse', child.session.turns[1]!.checkpoint!.git_ref), commit)
        deepEqual(JSON.parse(await readFile(ledger, 'utf8')), { sourceTurns: 4, children: [2, 2] })
      }
      await verifyHistories(observer)
      return verifyHistories
    } finally {
      const restored = await observer.request({
        type: 'updateSettings',
        settings: current.settings,
      })
      equal(restored.type, 'ack')
    }
  }
}

async function waitForForkSignal(peer: string) {
  const deadline = Date.now() + 15_000
  while (!(await Bun.file(join(peer, 'forked')).exists())) {
    if (Date.now() >= deadline) throw new Error('The provider did not reach the fork boundary.')
    await Bun.sleep(20)
  }
}

// Rewind the third prompt using the checkpoint at the end of turn two.
// The source and its previously forked sibling share the worktree.
async function checkProviderRewind(
  client: WakuClient,
  source: AgentSession,
  projectPath: string,
  cwd: string,
  peer: string,
  verifyUnchanged: () => Promise<void>,
) {
  const records = new Map<string, string>()
  const storage: Storage = {
    getItem: (key: string) => records.get(key) ?? null,
    setItem: (key: string, value: string) => {
      records.set(key, value)
    },
    removeItem: (key: string) => {
      records.delete(key)
    },
    get length() {
      return records.size
    },
    key: (index: number) => Array.from(records.keys())[index] ?? null,
    clear: () => records.clear(),
  }
  const message = source.messages[4]!
  const target = {
    taskId: source.id,
    messageId: message.id,
    turnId: source.turns[2]!.id,
    turnCount: 3,
    historyGeneration: source.history_generation ?? 0,
    cwd,
  }
  const prompt = 'Revised question three'
  const version = rewindMessageVersion(message)
  const attachment = message.attachments?.[0]
  ok(attachment)
  const original = await readFile(attachment.path, 'utf8')
  const flow = createRewindWorkflow(storage, cwd)
  let sends = 0
  async function failSend() {
    sends++
    throw new Error('Fixture stopped before replacement submission.')
  }
  const execute = () => flow.execute(client, target, prompt, version, failSend)
  const checkout = JSON.stringify(['local', cwd])
  let refreshes = 0
  const unsubscribe = subscribeWorkspaceInvalidation(client, 'shared-view', () => refreshes++, cwd)
  const release = beginGitOperation(checkout)
  ok(release)
  try {
    await rejects(execute(), /Git operation/)
    equal(flow.pending(source.id), null)
    equal(refreshes, 0)
  } finally {
    release()
  }
  const mode = join(peer, 'mode')
  await writeFile(mode, 'rejected')
  const refused = await execute()
  equal(refreshes, 1)
  equal(pendingGitOperation(checkout), undefined)
  ok(refused.kind === 'uncertain' && refused.phase === 'rewinding')
  ok(
    refused.message.includes('provider rewind') &&
      refused.message.includes('original worktree was restored'),
    refused.message,
  )
  equal(sends, 0)
  const failed = flow.pending(source.id)
  ok(failed && failed.prompt === prompt)
  await rejects(execute(), /already pending/)
  await verifyUnchanged()
  flow.clearAfterInspection(source.id, failed)

  await writeFile(mode, 'rewind')
  const retry = await execute()
  unsubscribe()
  equal(refreshes, 2)
  equal(pendingGitOperation(checkout), undefined)
  ok(retry.kind === 'uncertain' && retry.phase === 'sending', JSON.stringify(retry))
  equal(sends, 1)
  equal(await readFile(join(cwd, 'unstaged.txt'), 'utf8'), 'answer two\n')
  async function loadRewound(reader: WakuClient) {
    const loaded = await reader.request({ type: 'hydrateSession', sessionId: source.id })
    ok(loaded.type === 'session' && loaded.session)
    const task = loaded.session
    // GPUI 0.18.0 predates history_generation. Check it again on the One
    // daemon after the old daemon has opened and closed the same store.
    if (reader.checkedRewindAvailable || task.history_generation !== undefined)
      equal(task.history_generation, target.historyGeneration + 1)
    deepEqual(task.provider_cursor, { provider: 'codex', threadId: 'rewound-history' })
    deepEqual(
      task.messages.map((m) => m.id),
      source.messages.slice(0, 4).map((m) => m.id),
    )
    return task
  }
  const task = await loadRewound(client)
  const resumed = createRewindWorkflow(storage, cwd)
  const pending = resumed.pending(task.id)
  ok(pending && pending.phase === 'sending')
  deepEqual(pending.attachments, [attachment])
  equal(await inspectRewindReplacement(client, pending), 'not-observed')
  const drafts = createComposerDraftStore(client)
  try {
    await drafts.load()
    const moved = { ...task, workspace: { kind: 'local' as const } }
    await rejects(
      resumed.restore(task.id, pending, (record) =>
        restoreRewindDraft(drafts, moved, { projectPath, cwd: projectPath, incognito: false }, record),
      ),
      /checkout changed/,
    )
    deepEqual(resumed.pending(task.id), pending)
    equal(drafts.drafts[task.id], undefined)
    const restored = await resumed.restore(task.id, pending, (record) =>
      restoreRewindDraft(drafts, task, { projectPath, cwd, incognito: false }, record),
    )
    equal(restored, true)
    await rejects(execute(), /already pending/)
    resumed.clearAfterInspection(task.id, pending)
    equal(resumed.pending(task.id), null)
    equal(sends, 1)
  } finally {
    drafts.setClient(null)
  }
  return async (reader: WakuClient) => {
    await loadRewound(reader)
    const saved = await loadComposerDrafts(reader)
    const draft = saved.sessions?.[task.id]
    equal(draft?.text, prompt)
    deepEqual(draft?.attachments, [attachment])
    equal(await readFile(attachment.path, 'utf8'), original)
  }
}
