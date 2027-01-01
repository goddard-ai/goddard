import { gitTabMessage } from './panel-tabs'
import { createTerminalGitDraft } from './terminal-git'
import { watchCommitReview } from './git-commit-visit'
import { beginGitOperation, pendingGitOperation } from './git-operation'
import {
  matchingCommitReviews,
  mountedCommitReviews,
  pruneTaskReviews,
  rememberCommitReview,
  registerCommitReviews,
  taskCommitReviews,
} from './git-reviewed-patch'
import { actionJournal } from './action-journal'
import { suggestions } from './suggestion-settings'
import { subscribeWorkspaceInvalidation } from './workspace-invalidation'
import { gitShortcuts, gitShortcutProfile } from './git-shortcuts'
import { test, expect } from 'bun:test'
import type { AgentSession, GitPanelSnapshot, ProviderModel, WakuClient } from '@waku/client'
import { captureTaskCheckout, paletteGit, paletteTaskCheckout, sameGitTaskPrivacy } from './palette-git'
import { generationCatalog } from './generation-invocation'
import {
  generationLabel,
  preparePanelCommit,
  loadCommitRecovery,
  loadCommitReview,
  resumeCommitReview,
  refreshPushAvailability,
  resumePanelCommitReview,
  runCommitAction,
  type CommitAction,
} from './git-dialog-actions'

function fixture() {
  const reviewed = {
    branch: 'topic',
    head: 'abc',
    staged_revision: 'index',
    staged: [{ path: 'tracked', status: 'M', untracked: false, additions: 1, deletions: 0 }],
    unstaged: [],
    can_push: true,
    origin_url: 'origin',
    upstream: null,
  } as unknown as GitPanelSnapshot
  const state = {
    next: reviewed,
    repository: '/remote' as string | null,
    summaryBranch: reviewed.branch,
    staged: true,
    unstaged: false,
    patch: '-old\n+one\n' as string | null,
    numstat: '1\t1\tworking',
    afterPatch: () => {},
    active: true,
    lost: false,
    tip: { sha: 'abc', subject: 'Old commit' },
    unborn: false,
    afterInspect: () => {},
    afterProbe: () => {},
    models: [] as ProviderModel[],
    discovery: () => {},
    afterGeneration: () => {},
    afterHead: () => {},
  }
  const calls: any[] = []
  const values = new Map<string, string>()
  const storage = {
    getItem: (key: string) => values.get(key) ?? null,
    setItem: (key: string, v: string) => values.set(key, v),
    removeItem: (key: string) => values.delete(key),
  } as unknown as Storage
  type Connection = (state: 'connected' | 'disconnected') => void
  const connections = new Set<Connection>()
  const client = {
    connected: true,
    subscribeConnectionState(listener: Connection) {
      connections.add(listener)
      listener('connected')
      return () => connections.delete(listener)
    },
    async request({ type, operation, discoverModels }: any) {
      if (type === 'getSettings') return { type: 'settings', settings: {} }
      if (type === 'probeProvider') {
        if (discoverModels) state.discovery()
        state.afterProbe()
        return {
          type: 'providerProbe',
          probe: {
            installed: true,
            path: '/bin/agent',
            models: discoverModels ? state.models : [],
          },
        }
      }
      calls.push(operation)
      const reply = (result: unknown) => ({ type: 'workspace', result })
      switch (operation.type) {
        case 'inspectCommit':
          return reply({
            type: 'commitSnapshot',
            snapshot: {
              branch: state.summaryBranch, has_staged: state.staged, has_unstaged: state.unstaged, can_push: true,
              staged_additions: 1, additions: 3,
            },
          })
        case 'inspectBranchMetadata':
          if (!state.repository) throw new Error('Metadata unavailable')
          return reply({ type: 'branchMetadata', snapshot: { repository: state.repository } })
        case 'collectReviewDiff':
          state.afterPatch()
          if (state.patch === null) throw new Error('Patch unavailable')
          return reply({ type: 'reviewDiff', data: {
            source: operation.source, patch: state.patch, numstat: state.numstat, completeContext: true,
          } })
        case 'inspectGitPanel':
          state.afterInspect()
          return reply({ type: 'gitPanel', snapshot: state.next })
        case 'generateCommitMessage':
          state.afterGeneration()
          return reply({ type: 'commitMessage', message: ' generated subject ' })
        case 'listCommits':
          state.afterHead()
          return reply({ type: 'commits', entries: state.unborn ? [] : [state.tip] })
        case 'push':
          if (state.lost) throw new Error('Disconnected')
          return reply({ type: 'ack' })
        case 'commit':
          if (state.lost) throw new Error('Disconnected')
          return reply({ type: 'ack' })
        default:
          throw new Error(operation.type)
      }
    },
  } as unknown as WakuClient
  const context = {
    client,
    cwd: '/remote',
    base: 'main',
    checkout: 'remote',
    current: () => state.active,
    task: { provider: 'codex', incognito: true } as AgentSession,
  }
  const run = (action: CommitAction, message = 'subject') =>
    runCommitAction(context, { reviewed, workingPatch: null, stagedPatch: null, historyHead: undefined }, action, message, false, storage)
  return {
    context, state, run, calls, values, storage,
    connections,
    reconnect() {
      connections.forEach(listener => listener('disconnected'))
      connections.forEach(listener => listener('connected'))
    },
  }
}

test('commit dialog records only confirmed actions in Git order for the initiating task', async () => {
  const enabled = suggestions.state.enabled
  suggestions.state.enabled = true
  try {
    const f = fixture()
    const journal = actionJournal(f.context.client)
    f.context.task.id = crypto.randomUUID()
    await f.run('both')
    expect(journal.recent()).toEqual([])
    f.context.task.incognito = false
    await f.run('both', '  ')
    expect(journal.recent()).toEqual([])
    await f.run('both')
    expect(journal.recent()).toEqual(['commit', 'push'])
    expect(journal.latest(f.context.task.id)?.action).toBe('push')
    await f.run('push')
    await f.run('commit')
    f.state.lost = true
    await expect(f.run('both')).rejects.toThrow('Disconnected')
    expect(journal.recent()).toEqual(['commit', 'push', 'push', 'commit'])
  } finally {
    suggestions.state.enabled = enabled
  }
})

test('commit dialog does not dispatch or journal after a same-client reconnect', async () => {
  const f = fixture()
  f.state.afterHead = f.reconnect
  await expect(f.run('commit')).rejects.toThrow('checkout changed')
  expect(f.calls.map((operation) => operation.type)).not.toContain('commit')
  expect(f.values.size).toBe(0)
})

test('commit dialog rejects a summary captured for a different checkout state', async () => {
  const f = fixture()
  const original = f.state.next
  for (const change of [
    { branch: 'other' },
    { staged: [] },
    { unstaged: [{ path: 'new', status: '??', untracked: true, additions: 0, deletions: 0 }] },
    { can_push: false },
  ]) {
    f.state.next = { ...original, ...change }
    await expect(loadCommitReview(f.context)).rejects.toThrow('Reopen the dialog')
  }
})

test('blank confirm generates a reviewable subject without committing or pushing', async () => {
  const f = fixture()
  expect((await loadCommitReview(f.context)).counts).toMatchObject({
    staged_additions: 1,
    additions: 3,
  })
  expect(await f.run('both', '  ')).toEqual({ subject: 'generated subject' })
  expect(f.calls.filter((op) => op.type === 'generateCommitMessage')).toMatchObject([
    {
      type: 'generateCommitMessage',
      cwd: '/remote',
      include_unstaged: false,
      invocation: { provider: 'codex', binary: '/bin/agent' },
    },
  ])
  expect(f.calls.some((op) => op.type === 'commit' || op.type === 'push')).toBe(false)
  expect(await f.run('both', ' revised ')).toEqual({ notice: 'Committed and pushed changes' })
  expect(f.calls.at(-1)).toEqual({
    type: 'commit',
    cwd: '/remote',
    message: 'revised',
    include_unstaged: false,
    push: true,
  })
  expect(f.values.size).toBe(0)
})

test('a moved HEAD stops a reviewed commit before a request is sent', async () => {
  const f = fixture()
  f.state.next = { ...f.state.next, head: 'new-head' }
  await expect(f.run('commit')).rejects.toThrow('checkout changed after review')
  expect(f.calls.some((operation) => operation.type === 'commit')).toBe(false)
  expect(f.values.size).toBe(0)
})

test('a privacy change during preflight stops the commit before writing its message', async () => {
  const f = fixture()
  const initial = { id: 'task', incognito: false }
  let current = { ...initial }
  f.context.task = { ...f.context.task, ...initial }
  f.context.current = () => sameGitTaskPrivacy(initial, current)
  f.state.afterHead = () => {
    current = { ...current, incognito: true }
  }
  await expect(f.run('commit', 'private message')).rejects.toThrow('changed')
  expect(f.calls.some((operation) => operation.type === 'commit')).toBe(false)
  expect(f.values.size).toBe(0)
  expect(sameGitTaskPrivacy(initial, undefined)).toBe(false)
  expect(sameGitTaskPrivacy(initial, { id: 'other', incognito: false })).toBe(false)
})

test('palette checkout snapshots fence workspace, project, ownership, and privacy changes', () => {
  const task = {
    id: 'task',
    project_id: 'project',
    incognito: false,
    archived_at: null,
    workspace: { kind: 'worktree', path: '/repo/worktree', baseBranch: 'main' },
  } as AgentSession
  const initial = paletteTaskCheckout(task, '/repo')
  expect(initial).not.toBeNull()
  expect(paletteTaskCheckout({ ...task }, '/repo')).toBe(initial)
  expect(paletteTaskCheckout(task, '/moved')).not.toBe(initial)
  expect(paletteTaskCheckout({ ...task, project_id: 'other' }, '/repo')).not.toBe(initial)
  expect(paletteTaskCheckout({ ...task, incognito: true }, '/repo')).not.toBe(initial)
  expect(paletteTaskCheckout({ ...task, archived_at: 1 }, '/repo')).toBeNull()
  const workspace = task.workspace!
  if (workspace.kind !== 'worktree') throw new Error('Expected worktree')
  expect(
    paletteTaskCheckout({ ...task, workspace: { ...workspace, path: '/different' } }, '/repo'),
  ).not.toBe(initial)
  expect(
    paletteTaskCheckout({ ...task, workspace: { ...workspace, baseBranch: 'other' } }, '/repo'),
  ).not.toBe(initial)
  expect(
    paletteTaskCheckout({ ...task, workspace: { ...workspace, adoptedBy: 'successor' } }, '/repo'),
  ).toBeNull()
  expect(paletteTaskCheckout({ ...task, workspace: { kind: 'local' } }, '/repo')).not.toBe(initial)
})

test('a moved task checkout during preflight does not dispatch a commit', async () => {
  const f = fixture()
  let task = { id: 'task', project_id: 'p', workspace: { kind: 'local' } } as AgentSession
  const initial = paletteTaskCheckout(task, '/repo')
  f.context.task = task
  f.context.current = () => initial !== null && initial === paletteTaskCheckout(task, '/repo')
  f.state.afterHead = () => {
    task = { ...task, workspace: { kind: 'newWorktree' } }
  }
  await expect(f.run('commit')).rejects.toThrow('changed')
  expect(f.calls.some((operation) => operation.type === 'commit')).toBe(false)
  expect(f.values.size).toBe(0)
})
test('dismissing during provider lookup prevents generation on the old checkout', async () => {
  const f = fixture()
  f.state.afterProbe = () => {
    f.state.active = false
  }
  await expect(f.run('generate')).rejects.toThrow('checkout changed')
  expect(f.calls).toEqual([])
})
test('commit review rejects branch, file and remote changes before submission', async () => {
  const f = fixture()
  const original = f.state.next
  for (const patch of [{ branch: 'other' }, { staged: [] }, { origin_url: 'changed' }]) {
    f.state.next = { ...original, ...patch }
    await expect(f.run('both')).rejects.toThrow('changed')
  }
  expect(f.calls.some((op) => op.type === 'commit')).toBe(false)
  expect(f.values.size).toBe(0)
})
test('unconfirmed private commit leaves a redacted receipt and prevents duplicate submission', async () => {
  const f = fixture()
  f.state.lost = true
  await expect(f.run('commit', 'secret subject')).rejects.toThrow('Disconnected')
  expect([...f.values.values()][0]).toMatch(/^pending:/)
  expect([...f.values.values()][0]).not.toContain('secret')
  await expect(f.run('commit')).rejects.toThrow('pending Git')
  expect(f.calls.filter((op) => op.type === 'commit')).toHaveLength(1)
})
test('push with no message publishes the reviewed branch without generating or committing', async () => {
  const f = fixture()
  expect(await f.run('push', '')).toEqual({ notice: 'Pushed changes' })
  expect(f.calls.map((op) => op.type)).toEqual(['inspectGitPanel', 'push'])
})

function model(id: string, name: string, is_default = false) {
  return { id, name, is_default } as ProviderModel
}

test('generation footer uses the pinned tier and the owning catalog display name', () => {
  const catalog = [
    model('other', 'Task model', true),
    model('gpt-5.6-luna', 'GPT-5.6-Luna'),
    model('claude-haiku-4-5', 'Claude Haiku 4.5'),
  ]
  expect(generationLabel({ provider: 'codex', model: 'other' }, catalog, 'en')).toBe(
    'Codex CLI · GPT-5.6-Luna',
  )
  expect(generationLabel({ provider: 'claude', model: 'other' }, catalog, 'en')).toBe(
    'Claude Code · Claude Haiku 4.5',
  )
  expect(generationLabel({ provider: 'claude', model: null }, [], 'en')).toBe(
    'Claude Code · claude-haiku-4-5',
  )
  expect(generationLabel({ provider: 'cursor', model: 'custom' }, catalog, 'en')).toBe(
    'Cursor CLI · custom',
  )
})

test('commit footer matches packed model aliases, localized names and the provider default', () => {
  const auto = { ...model('default', 'Auto', true), name_i18n: { key: 'models.auto' } }
  const catalog = [model('other', 'Other'), auto]
  for (const id of [null, 'auto', 'cursor-default']) {
    expect(generationLabel({ provider: 'cursor', model: id }, catalog, 'ja')).toBe(
      'Cursor CLI · 自動',
    )
  }
  expect(generationLabel({ provider: 'cursor', model: null }, [], 'ja')).toBe('Cursor CLI')
})

test('dialog and panel generate with the preferred model on their own daemon', async () => {
  for (const source of ['dialog', 'panel']) {
    const f = fixture()
    f.context.task.provider = 'cursor'
    f.state.models = [model('first', 'First'), model(source, 'Preferred', true)]
    const review = await loadCommitReview(f.context)
    if (source === 'dialog') {
      const generationModels = await generationCatalog(f.context.client, 'cursor')
      f.state.discovery = () => {
        throw new Error('Catalog already loaded')
      }
      await runCommitAction(
        { ...f.context, generationModels },
        review,
        'generate',
        '',
        false,
        f.storage,
      )
    } else {
      await preparePanelCommit(f.context, review, [], false, '', () => {})
    }
    expect(f.calls.find((op) => op.type === 'generateCommitMessage').invocation.model).toBe(source)
  }
})

test('commit generation respects explicit models, first-model fallback and unavailable discovery', async () => {
  for (const mode of ['explicit', 'first', 'unavailable', 'dismissed']) {
    const f = fixture()
    f.context.task.provider = 'cursor'
    f.context.task.model = mode === 'explicit' ? 'chosen-high' : null
    f.state.models = [model('first', 'First')]
    let probes = 0
    f.state.discovery = () => {
      probes++
      if (mode === 'unavailable') throw new Error('No catalog')
      if (mode === 'dismissed') f.state.active = false
    }
    if (mode === 'dismissed') {
      await expect(f.run('generate')).rejects.toThrow('checkout changed')
      expect(f.calls.some((op) => op.type === 'generateCommitMessage')).toBe(false)
      continue
    }
    await f.run('generate')
    expect(probes).toBe(mode === 'explicit' ? 0 : 1)
    expect(f.calls.find((op) => op.type === 'generateCommitMessage').invocation.model).toBe(
      mode === 'explicit' ? 'chosen-high' : mode === 'first' ? 'first' : null,
    )
  }
})

test('commit dialog keeps multiline entry and IME composition separate from action shortcuts', () => {
  const shortcuts = gitShortcuts(gitShortcutProfile('CommitDialog'))
  const commitShortcut = (event: typeof enter) => shortcuts.match(event, event.isComposing, true)
  const enter = {
    key: 'Enter',
    metaKey: false,
    ctrlKey: false,
    altKey: false,
    shiftKey: false,
    isComposing: false,
  }
  expect(commitShortcut(enter)).toBeNull()
  expect(commitShortcut({ ...enter, key: 'Escape' })).toBe('dismiss')
  expect(commitShortcut({ ...enter, key: 'Escape', isComposing: true })).toBeNull()
  const chord = { ...enter, metaKey: true }
  expect(commitShortcut(chord)).toBe('commit')
  expect(commitShortcut({ ...chord, key: 'g' })).toBe('generate')
  for (const modifier of ['shiftKey', 'altKey', 'ctrlKey', 'isComposing']) {
    expect(commitShortcut({ ...chord, [modifier]: true })).toBeNull()
  }
})

test('an uncertain task commit reopens read-only and shows the original scope and current HEAD', async () => {
  const f = fixture()
  const original = Object.getOwnPropertyDescriptor(globalThis, 'localStorage')
  const task = {
    id: 'task', status: 'idle', detail_loaded: false,
    workspace: { kind: 'worktree', path: '/remote', branch: 'topic', baseBranch: 'main' },
  } as AgentSession
  f.context.task = task
  f.context.checkout = JSON.stringify(['east', '/remote'])
  f.state.lost = true
  await expect(f.run('both', 'Commit subject')).rejects.toThrow('Disconnected')
  f.state.tip = { sha: 'def', subject: 'Commit subject' }
  f.state.next = { ...f.state.next, head: 'def' }
  try {
    Object.defineProperty(globalThis, 'localStorage', { value: f.storage, configurable: true })
    const palette = paletteGit(task, f.context.client, 'east', '/repo', () => true,
      () => {}, () => {}, () => {})
    expect(palette?.commit?.pendingCommit).toBeString()
    expect(palette?.commands).toEqual([])
    expect(palette?.land).toBeNull()
    expect(palette?.canChange).toBeFalse()
    expect(palette?.base).toBeNull()
    const context = palette!.commit!
    const receipt = context.pendingCommit!
    const review = await loadCommitRecovery(context, receipt, f.storage)
    expect(review).toMatchObject({
      intent: { headBefore: 'abc', includeUnstaged: false, message: 'Commit subject', push: true },
      branch: 'topic', head: 'def', subject: 'Commit subject',
    })
    for (const other of [null, { ...task, id: 'other' }, { ...task, incognito: true }]) {
      const hidden = await loadCommitRecovery({ ...context, task: other }, receipt, f.storage)
      expect(hidden.intent).toBeNull()
      expect(hidden.subject).toBeUndefined()
    }
    await palette!.run('push')
    await expect(f.run('both')).rejects.toThrow('pending Git')
    expect(f.calls.filter((op) => op.type === 'commit' || op.type === 'push')).toHaveLength(1)
    expect(f.values.size).toBe(1)
    expect(context.available()).toBe(false)
    const resumed = await resumeCommitReview(context, review, f.storage, receipt)
    expect(context.available()).toBe(true)
    expect(resumed.message).toBe('')
    expect(resumed.include).toBe(false)
    expect(f.calls.filter(op => op.type === 'commit' || op.type === 'push')).toHaveLength(1)
    f.state.lost = false
    await runCommitAction(context, resumed.review, 'push', '', false, f.storage)
    expect(f.calls.filter(op => op.type === 'commit' || op.type === 'push').map(op => op.type))
      .toEqual(['commit', 'push'])
  } finally {
    if (original) Object.defineProperty(globalThis, 'localStorage', original)
    else Reflect.deleteProperty(globalThis, 'localStorage')
  }
})

test('commit recovery rejects stale history, reconnects and replaced attempts', async () => {
  for (const change of ['head', 'connection', 'attempt', 'selection']) {
    const f = fixture()
    f.state.lost = true
    await expect(f.run('commit')).rejects.toThrow('Disconnected')
    const receipt = [...f.values.values()][0]!
    f.state.afterHead = () => {
      if (change === 'head') f.state.next = { ...f.state.next, head: 'changed' }
      if (change === 'connection') f.reconnect()
      if (change === 'attempt') f.values.set('goddard.one.pending-commit:remote', 'pending:other')
      if (change === 'selection') f.state.active = false
    }
    await expect(loadCommitRecovery(f.context, receipt, f.storage)).rejects.toThrow('changed')
    expect(f.values.size).toBe(1)
  }
})

function mixedChanges() {
  const f = fixture()
  f.state.unstaged = true
  f.state.next = { ...f.state.next, unstaged: [
    { path: 'working', status: 'M', untracked: false, additions: 1, deletions: 1 },
  ] }
  return f
}

test('commit totals count untracked project files once and keep net tracked edits', async () => {
  const f = mixedChanges()
  f.state.next = { ...f.state.next, unstaged: [
    ...f.state.next.unstaged,
    { path: 'new', status: '?', untracked: true, additions: 0, deletions: 0 },
    { path: 'outside', status: '?', untracked: true, additions: 0, deletions: 0 },
  ] }
  f.state.numstat = '2\t1\tworking\n4\t0\tnew'
  expect((await loadCommitReview(f.context)).counts.additions).toBe(7)
  f.state.staged = false
  f.state.next = { ...f.state.next, staged: [] }
  expect((await loadCommitReview(f.context)).counts).toMatchObject({ additions: 6, deletions: 1 })
})

test('an empty project patch blocks Commit All before generation or journal writes', async () => {
  const f = mixedChanges()
  f.state.patch = ''
  f.state.numstat = ''
  expect((await loadCommitReview(f.context)).counts).toMatchObject({
    has_staged: true, has_unstaged: false, additions: 1,
  })
  f.state.staged = false
  f.state.next = { ...f.state.next, staged: [] }
  const review = await loadCommitReview(f.context)
  expect(review.counts.has_unstaged).toBe(false)
  for (const message of ['', 'Commit project']) {
    await expect(runCommitAction(
      f.context, review, 'commit', message, true, f.storage,
    )).rejects.toThrow('There are no changes to commit')
  }
  expect(f.calls.some(op => ['generateCommitMessage', 'commit'].includes(op.type))).toBe(false)
  expect(f.values.size).toBe(0)
})

test('same-count edits prevent generation, commit and commit-and-push without a receipt', async () => {
  for (const action of ['generate', 'commit', 'both'] as const) {
    const f = mixedChanges()
    const review = await loadCommitReview(f.context)
    f.state.patch = '-old\n+two\n'
    await expect(runCommitAction(f.context, review, action, 'message', true, f.storage))
      .rejects.toThrow('Files changed since review')
    expect(f.calls.filter(op => op.type === 'collectReviewDiff')).toEqual([
      { type: 'collectReviewDiff', cwd: '/remote', source: 'unstaged' },
      { type: 'collectReviewDiff', cwd: '/remote', source: 'unstaged' },
    ])
    expect(f.calls.some(op => ['generateCommitMessage', 'commit', 'push'].includes(op.type))).toBe(false)
    expect(f.values.size).toBe(0)
  }
})

test('unavailable working patch blocks only actions that include the working copy', async () => {
  const f = mixedChanges()
  f.state.patch = null
  const review = await loadCommitReview(f.context)
  await expect(runCommitAction(f.context, review, 'commit', 'all', true, f.storage))
    .rejects.toThrow('Could not verify unstaged changes')
  expect(f.values.size).toBe(0)
  await runCommitAction(f.context, review, 'commit', 'index', false, f.storage)
  expect(f.calls.at(-1)).toMatchObject({ type: 'commit', include_unstaged: false })
})

test('reconnect while checking the patch invalidates the commit visit', async () => {
  const f = mixedChanges()
  const review = await loadCommitReview(f.context)
  f.state.afterPatch = f.reconnect
  await expect(runCommitAction(f.context, review, 'both', 'message', true, f.storage))
    .rejects.toThrow('checkout changed')
  expect(f.calls.some(op => op.type === 'commit')).toBe(false)
  expect(f.values.size).toBe(0)
})

test('the dialog accepts generated text only for the changes still in scope', async () => {
  for (const change of ['index', 'working', 'excluded'] as const) {
    const f = mixedChanges()
    const review = await loadCommitReview(f.context)
    f.state.afterGeneration = () => {
      if (change === 'index') f.state.next = { ...f.state.next, staged_revision: 'replacement' }
      else f.state.patch = '-old\n+two\n'
    }
    const generation = runCommitAction(f.context, review, 'both', '', change === 'working', f.storage)
    if (change === 'excluded') expect(await generation).toEqual({ subject: 'generated subject' })
    else await expect(generation).rejects.toThrow(/checkout changed|Files changed since review/)
    expect(f.calls.filter(op => op.type === 'generateCommitMessage')).toHaveLength(1)
    expect(f.calls.some(op => op.type === 'commit' || op.type === 'push')).toBe(false)
    expect(f.values.size).toBe(0)
  }
})

test('a generated subject does not authorize a later edit to the working copy', async () => {
  const f = mixedChanges()
  const review = await loadCommitReview(f.context)
  const generated = await runCommitAction(f.context, review, 'both', '', true, f.storage)
  expect(generated.subject).toBe('generated subject')
  f.state.patch = '-old\n+two\n'
  await expect(runCommitAction(f.context, review, 'both', generated.subject!, true, f.storage))
    .rejects.toThrow('Files changed since review')
  expect(f.calls.some(op => op.type === 'commit' || op.type === 'push')).toBe(false)
  expect(f.values.size).toBe(0)
})

test('another commit receipt arriving during patch verification is retained', async () => {
  const f = mixedChanges()
  const review = await loadCommitReview(f.context)
  const key = 'goddard.one.pending-commit:remote'
  f.state.afterPatch = () => { f.values.set(key, 'other') }
  await expect(runCommitAction(f.context, review, 'commit', 'message', true, f.storage))
    .rejects.toThrow('pending Git operations')
  expect(f.calls.some(op => op.type === 'commit')).toBe(false)
  expect(f.values.get(key)).toBe('other')
})

function legacyIndex() {
  const f = fixture()
  f.state.next = { ...f.state.next, staged_revision: undefined, head: undefined }
  return f
}

test('legacy review catches equal-count staged edits before dispatch or journal writes', async () => {
  for (const action of ['generate', 'commit', 'both'] as const) {
    const f = legacyIndex()
    const review = await loadCommitReview(f.context)
    expect(review.historyHead).toBe('abc')
    expect(review.stagedPatch?.data.source).toBe('staged')
    f.state.patch = '-old\n+two\n'
    await expect(runCommitAction(f.context, review, action, 'message', false, f.storage))
      .rejects.toThrow('Files changed since review')
    expect(f.calls.some(op => ['commit', 'push', 'generateCommitMessage'].includes(op.type))).toBe(false)
    expect(f.values.size).toBe(0)
  }
})

test('missing history cannot authorize a legacy commit even if the staged patch is unchanged', async () => {
  for (const action of ['commit', 'both'] as const) {
    for (const missing of ['review', 'dispatch', 'both']) {
      const f = legacyIndex()
      const fail = () => { throw new Error('history unavailable') }
      if (missing !== 'dispatch') f.state.afterHead = fail
      const review = await loadCommitReview(f.context)
      f.state.afterHead = missing === 'review' ? () => {} : fail
      await expect(runCommitAction(f.context, review, action, 'subject', false, f.storage))
        .rejects.toThrow('Could not verify')
      expect(f.calls.some(op => op.type === 'commit' || op.type === 'push')).toBe(false)
      expect(f.values.size).toBe(0)
    }
  }
})

test('an empty history permits a first commit only while the branch remains unborn', async () => {
  const f = legacyIndex()
  f.state.unborn = true
  const review = await loadCommitReview(f.context)
  expect(review.historyHead).toBeNull()
  f.state.unborn = false
  await expect(runCommitAction(f.context, review, 'commit', 'first', false, f.storage))
    .rejects.toThrow('checkout changed after review')
  expect(f.values.size).toBe(0)
  f.state.unborn = true
  await runCommitAction(f.context, review, 'commit', 'first', false, f.storage)
  expect(f.calls.filter(op => op.type === 'commit')).toHaveLength(1)
})

test('modern commit recovery records the reviewed HEAD if history is unavailable', async () => {
  const f = fixture()
  f.context.task = { id: 'task', incognito: false } as AgentSession
  f.state.tip.sha = 'different'
  await expect(f.run('commit')).rejects.toThrow('checkout changed after review')
  expect(f.values.size).toBe(0)
  f.state.afterHead = () => { throw new Error('history unavailable') }
  f.state.lost = true
  await expect(f.run('commit')).rejects.toThrow('Disconnected')
  const receipt = f.values.get('goddard.one.pending-commit:remote')!
  expect(JSON.parse(receipt).headBefore).toBe('abc')
})

test('legacy HEAD changes invalidate identical staged patches', async () => {
  const f = legacyIndex()
  const review = await loadCommitReview(f.context)
  f.state.tip = { sha: 'new-tip', subject: 'Empty commit' }
  await expect(runCommitAction(f.context, review, 'commit', 'subject', false, f.storage))
    .rejects.toThrow('checkout changed after review')
  expect(f.calls.some(op => op.type === 'commit')).toBe(false)
  expect(f.values.size).toBe(0)
})

test('unavailable legacy staged data cannot authorize an unchecked commit', async () => {
  const f = legacyIndex()
  f.state.patch = null
  const review = await loadCommitReview(f.context)
  f.state.patch = '-old\n+two\n'
  await expect(runCommitAction(f.context, review, 'commit', 'subject', false, f.storage))
    .rejects.toThrow('Could not verify staged changes')
  expect(f.values.size).toBe(0)
  const fresh = await loadCommitReview(f.context)
  await runCommitAction(f.context, fresh, 'commit', 'subject', false, f.storage)
  expect(f.calls.at(-1)).toMatchObject({ type: 'commit', include_unstaged: false })
})

test('modern snapshots avoid fallback reads and legacy reconnects invalidate staged checks', async () => {
  const modern = fixture()
  await loadCommitReview(modern.context)
  expect(modern.calls.map(op => op.type)).toEqual(['inspectGitPanel', 'inspectCommit'])
  const f = legacyIndex()
  const review = await loadCommitReview(f.context)
  f.state.afterPatch = f.reconnect
  await expect(runCommitAction(f.context, review, 'commit', 'subject', false, f.storage))
    .rejects.toThrow('checkout changed')
  expect(f.calls.some(op => op.type === 'commit')).toBe(false)
  expect(f.values.size).toBe(0)
})

test('legacy staged and working patch reads never hold the same index lock concurrently', async () => {
  const f = mixedChanges()
  f.state.next = { ...f.state.next, staged_revision: undefined }
  const request = f.context.client.request.bind(f.context.client)
  let busy = false
  const sources: string[] = []
  const client = {
    ...f.context.client,
    async request(...args: Parameters<WakuClient['request']>) {
      const command = args[0]
      if (command.type !== 'workspace' || command.operation.type !== 'collectReviewDiff')
        return request(...args)
      if (busy) throw new Error('index.lock already exists')
      busy = true
      sources.push(String(command.operation.source))
      try {
        await Promise.resolve()
        return await request(...args)
      } finally {
        busy = false
      }
    },
  } as WakuClient
  const context = { ...f.context, client }
  const review = await loadCommitReview(context)
  expect(review.stagedPatch?.data.source).toBe('staged')
  expect(review.workingPatch?.data.source).toBe('unstaged')
  await runCommitAction(context, review, 'commit', 'message', true, f.storage)
  expect(sources).toEqual(['staged', 'unstaged', 'staged', 'unstaged'])
  expect(f.calls.at(-1)).toMatchObject({ type: 'commit', include_unstaged: true })
})

test('legacy clean push checks the reviewed tip and ignores subsequent file edits', async () => {
  const f = legacyIndex()
  const edited = f.state.next
  f.state.staged = false
  f.state.next = { ...edited, staged: [], unstaged: [] }
  const review = await loadCommitReview(f.context)
  expect(review.historyHead).toBe('abc')
  const push = () => runCommitAction(f.context, review, 'push', '', false, f.storage)
  f.state.tip.sha = 'new'
  await expect(push()).rejects.toThrow('commit changed')
  f.state.tip.sha = 'abc'
  f.state.afterHead = f.reconnect
  await expect(push()).rejects.toThrow('current commit')
  f.state.afterHead = () => {}
  f.state.next = edited
  await push()
  expect(f.calls.filter(op => op.type === 'push')).toHaveLength(1)
  expect(f.calls.some(op => op.type === 'collectReviewDiff')).toBe(false)
  expect(f.values.size).toBe(0)
})

test('legacy push cannot use missing history as evidence of an unchanged commit', async () => {
  for (const unavailable of ['review', 'dispatch']) {
    const f = legacyIndex()
    const fail = () => { throw new Error('history unavailable') }
    if (unavailable === 'review') f.state.afterHead = fail
    const review = await loadCommitReview(f.context)
    f.state.afterHead = unavailable === 'dispatch' ? fail : () => {}
    await expect(runCommitAction(f.context, review, 'push', '', false, f.storage))
      .rejects.toThrow('Could not confirm')
    expect(f.calls.some(op => op.type === 'push')).toBe(false)
  }
})

test('recovery restores only the owning task subject on an unchanged HEAD', async () => {
  for (const mode of ['same', 'other', 'private', 'moved', 'legacy']) {
    const f = fixture()
    f.context.task = { id: 'a', incognito: mode === 'private' } as AgentSession
    f.state.lost = true
    await expect(f.run('commit', 'My subject')).rejects.toThrow('Disconnected')
    if (mode === 'legacy') {
      const legacy = JSON.parse([...f.values.values()][0]!)
      delete legacy.taskId
      f.values.set('goddard.one.pending-commit:remote', JSON.stringify(legacy))
    }
    const receipt = [...f.values.values()][0]!
    if (mode === 'other') f.context.task = { id: 'b' } as AgentSession
    if (mode === 'moved') {
      f.state.tip = { sha: 'def', subject: 'New commit' }
      f.state.next = { ...f.state.next, head: 'def' }
    }
    const recovery = await loadCommitRecovery(f.context, receipt, f.storage)
    if (mode === 'same' || mode === 'moved') {
      expect(recovery.intent?.message).toBe('My subject')
      expect(recovery.subject).toBe(f.state.tip.subject)
    } else {
      expect(recovery.intent).toBeNull()
      expect(recovery.subject).toBeUndefined()
    }
    await expect(f.run('both')).rejects.toThrow('pending Git')
    expect([...f.values.values()]).toEqual([receipt])
    const resumed = await resumeCommitReview(f.context, recovery, f.storage, receipt)
    expect(resumed.message).toBe(mode === 'same' ? 'My subject' : '')
    expect(resumed.include).toBe(['other', 'private', 'legacy'].includes(mode))
    expect(f.calls.filter(op => op.type === 'commit' || op.type === 'push')).toHaveLength(1)
  }
})

test('Commit All recovery compares the working patch without storing its contents', async () => {
  for (const surface of ['panel', 'dialog']) {
    for (const change of ['same', 'edited', 'unavailable', 'clean', 'numstat']) {
      const f = mixedChanges()
      f.context.task = { id: 'owner' } as AgentSession
      f.state.lost = true
      f.state.patch = '-old\n+private contents\n'
      const review = await loadCommitReview(f.context)
      await expect(runCommitAction(f.context, review, 'commit', 'Reviewed all', true, f.storage))
        .rejects.toThrow('Disconnected')
      const receipt = [...f.values.values()][0]!
      expect(receipt).not.toContain('private contents')
      const recovery = await loadCommitRecovery(f.context, receipt, f.storage)
      expect(recovery.intent?.workingRevisionBefore).toMatch(/^[0-9a-f]{64}$/)
      if (change === 'edited') f.state.patch = '-old\n+replacement text\n'
      if (change === 'unavailable') f.state.patch = null
      if (change === 'numstat') f.state.numstat = '2\t1\tworking'
      if (change === 'clean') {
        f.state.next = { ...f.state.next, unstaged: [] }
        f.state.unstaged = false
      }
      const expected = change === 'same' ? 'Reviewed all' : ''
      if (surface === 'panel') {
        const next = await resumePanelCommitReview(f.context, review, f.storage, receipt)
        expect(next.recoveredIntent?.message ?? '').toBe(expected)
      } else {
        const next = await resumeCommitReview(f.context, recovery, f.storage, receipt)
        expect(next.message).toBe(expected)
        expect(next.include).toBe(change === 'same')
      }
      expect(f.values.size).toBe(0)
      expect(f.calls.filter(op => op.type === 'commit')).toHaveLength(1)
    }
  }
})

test('Commit All distinguishes a clean working copy from newly unstaged edits', async () => {
  const f = fixture()
  f.context.task = { id: 'owner' } as AgentSession
  f.state.lost = true
  const review = await loadCommitReview(f.context)
  await expect(runCommitAction(f.context, review, 'commit', 'Clean when reviewed', true, f.storage))
    .rejects.toThrow('Disconnected')
  const receipt = [...f.values.values()][0]!
  const recovery = await loadCommitRecovery(f.context, receipt, f.storage)
  expect(recovery.intent?.workingRevisionBefore).toBe('clean')
  f.state.next = mixedChanges().state.next
  f.state.unstaged = true
  const next = await resumeCommitReview(f.context, recovery, f.storage, receipt)
  expect(next.message).toBe('')
  expect(next.include).toBeFalse()
})

test('panel Commit All binds non-private drafts to the verified working patch', async () => {
  const f = mixedChanges()
  f.state.next = { ...f.state.next, staged: [] }
  f.state.staged = false
  const review = await loadCommitReview(f.context)
  const prepare = () => preparePanelCommit(f.context, review, [], true, 'Subject', () => {})
  f.context.task = { id: 'owner', incognito: true } as AgentSession
  expect((await prepare()).workingRevisionBefore).toBeUndefined()
  f.context.task = { id: 'owner' } as AgentSession
  const revision = (await prepare()).workingRevisionBefore
  expect(revision).toMatch(/^[0-9a-f]{64}$/)
  expect((await prepare()).workingRevisionBefore).toBe(revision)
})

test('a staged-only retry ignores unrelated working changes and skips the panel patch read', async () => {
  const f = mixedChanges()
  f.context.task = { id: 'owner' } as AgentSession
  f.state.lost = true
  const review = await loadCommitReview(f.context)
  await expect(runCommitAction(f.context, review, 'commit', 'Index only', false, f.storage))
    .rejects.toThrow('Disconnected')
  const receipt = [...f.values.values()][0]!
  f.calls.length = 0
  f.state.patch = '-old\n+replacement\n'
  const next = await resumePanelCommitReview(f.context, review, f.storage, receipt)
  expect(next.recoveredIntent?.message).toBe('Index only')
  expect(f.calls.some(op => op.type === 'collectReviewDiff')).toBeFalse()
})

test('restaging at the same HEAD cannot reuse an interrupted commit subject', async () => {
  const f = fixture()
  f.context.task = { id: 'owner' } as AgentSession
  f.state.lost = true
  await expect(f.run('commit', 'Original index')).rejects.toThrow('Disconnected')
  const receipt = [...f.values.values()][0]!
  const recovery = await loadCommitRecovery(f.context, receipt, f.storage)
  expect(recovery.intent?.stagedRevisionBefore).toBe('index')
  // Replace the staged blob while preserving file names and line counts.
  f.state.next = { ...f.state.next, staged_revision: 'replacement' }
  const resumed = await resumeCommitReview(f.context, recovery, f.storage, receipt)
  expect(resumed.review.reviewed.staged_revision).toBe('replacement')
  expect(resumed.message).toBe('')
  expect(resumed.include).toBeFalse()
  expect(f.values.size).toBe(0)
  expect(f.calls.filter(op => op.type === 'commit')).toHaveLength(1)
})

test('a different branch at the same HEAD never inherits an interrupted commit draft', async () => {
  const f = fixture()
  f.context.task = { id: 'owner' } as AgentSession
  f.state.lost = true
  const review = await loadCommitReview(f.context)
  await expect(runCommitAction(f.context, review, 'both', 'Topic only', true, f.storage))
    .rejects.toThrow('Disconnected')
  const receipt = [...f.values.values()][0]!
  f.state.next = { ...f.state.next, branch: 'other' }
  f.state.summaryBranch = 'other'
  const recovery = await loadCommitRecovery(f.context, receipt, f.storage)
  expect(recovery.head).toBe('abc')
  const resumed = await resumeCommitReview(f.context, recovery, f.storage, receipt)
  expect(resumed.message).toBe('')
  expect(resumed.include).toBe(false)
  expect(recovery.intent?.branchBefore).toBe('topic')
  expect(f.values.size).toBe(0)
  expect(f.calls.filter(op => op.type === 'commit' || op.type === 'push')).toHaveLength(1)
})

test('an interrupted acknowledgement preserves the draft until a fresh review succeeds', async () => {
  const f = fixture()
  f.context.task = { id: 'owner' } as AgentSession
  f.state.lost = true
  await expect(f.run('commit', 'Keep this draft')).rejects.toThrow('Disconnected')
  const key = 'goddard.one.pending-commit:remote'
  const receipt = f.values.get(key)!
  const recovery = await loadCommitRecovery(f.context, receipt, f.storage)
  const pending = resumeCommitReview(f.context, recovery, f.storage, receipt)
  f.reconnect()
  await expect(pending).rejects.toThrow('changed')
  expect(f.values.get(key)).toBe(receipt)
  const reopened = await loadCommitRecovery(f.context, receipt, f.storage)
  const resumed = await resumeCommitReview(f.context, reopened, f.storage, receipt)
  expect(resumed.message).toBe('Keep this draft')
  expect(f.values.has(key)).toBeFalse()
  expect(f.calls.filter(op => op.type === 'commit' || op.type === 'push')).toHaveLength(1)
})

test('a changed destination, HEAD, selection or pending operation blocks resumed commit review', async () => {
  for (const change of ['head', 'history', 'remote', 'receipt', 'sync', 'task', 'reconnect']) {
    const f = fixture()
    f.state.lost = true
    await expect(f.run('both')).rejects.toThrow('Disconnected')
    const receipt = [...f.values.values()][0]!
    const recovery = await loadCommitRecovery(f.context, receipt, f.storage)
    if (change === 'head') f.state.next = { ...f.state.next, head: 'another' }
    if (change === 'history') {
      f.state.next = { ...f.state.next, head: undefined }
      f.state.afterHead = () => { throw new Error('History unavailable') }
    }
    if (change === 'remote') f.state.next = { ...f.state.next, origin_url: 'another' }
    const pending = resumeCommitReview(f.context, recovery, f.storage, receipt)
    if (change === 'receipt') f.values.set('goddard.one.pending-commit:remote', 'new')
    if (change === 'sync') f.values.set('goddard.one.pending-sync:remote', 'new')
    if (change === 'task') f.state.active = false
    if (change === 'reconnect') f.reconnect()
    await expect(pending).rejects.toThrow('changed')
    expect(f.values.get('goddard.one.pending-commit:remote')).toBe(
      change === 'receipt' ? 'new' : receipt,
    )
    expect(f.calls.filter(op => op.type === 'commit' || op.type === 'push')).toHaveLength(1)
  }
})

test('panel confirmation keeps the receipt through interrupted or stale checkout reads', async () => {
  const f = fixture()
  const baseline = await loadCommitReview(f.context)
  const key = 'goddard.one.pending-commit:remote'
  const receipt = 'pending:original'
  f.values.set(key, receipt)
  const confirm = () => resumePanelCommitReview(f.context, baseline, f.storage, receipt)
  const pending = confirm()
  f.reconnect()
  await expect(pending).rejects.toThrow('changed')
  expect(f.values.get(key)).toBe(receipt)
  for (const change of [{ head: 'new' }, { branch: 'other' }, { origin_url: 'other' }]) {
    f.state.next = { ...baseline.reviewed, ...change }
    await expect(confirm()).rejects.toThrow('changed')
    expect(f.values.get(key)).toBe(receipt)
  }
  f.state.next = baseline.reviewed
  const replaced = confirm()
  f.values.set(key, 'pending:new')
  await expect(replaced).rejects.toThrow('changed')
  expect(f.values.get(key)).toBe('pending:new')
  expect(f.calls.every(op => op.type.startsWith('inspect'))).toBeTrue()
})

test('panel confirmation verifies clean legacy history before clearing its own receipt', async () => {
  const f = fixture()
  f.state.next = { ...f.state.next, staged: [], can_push: false, head: undefined }
  const key = 'goddard.one.pending-commit:remote'
  const receipt = 'pending:legacy'
  f.values.set(key, receipt)
  const baseline = { reviewed: f.state.next, historyHead: 'abc', stagedPatch: null }
  const confirm = () => resumePanelCommitReview(f.context, baseline, f.storage, receipt)
  f.state.afterHead = () => { throw new Error('History unavailable') }
  await expect(confirm()).rejects.toThrow('changed')
  expect(f.values.get(key)).toBe(receipt)
  f.state.afterHead = () => {}
  expect((await confirm()).historyHead).toBe('abc')
  expect(f.values.has(key)).toBeFalse()
  expect(f.calls.map(op => op.type)).toEqual([
    'inspectGitPanel', 'listCommits', 'inspectGitPanel', 'listCommits',
  ])
})

test('only confirmed empty history permits acknowledging an uncertain first commit', async () => {
  const f = fixture()
  f.state.next = { ...f.state.next, head: undefined }
  f.state.unborn = true
  const key = 'goddard.one.pending-commit:remote'
  const receipt = 'pending:first'
  f.values.set(key, receipt)
  f.state.afterHead = () => { throw new Error('History unavailable') }
  const unknown = await loadCommitRecovery(f.context, receipt, f.storage)
  await expect(resumeCommitReview(f.context, unknown, f.storage, receipt))
    .rejects.toThrow('verify commit history')
  expect(f.values.get(key)).toBe(receipt)
  f.state.afterHead = () => {}
  const first = await loadCommitReview(f.context)
  expect(first.historyHead).toBeNull()
  const resumed = await resumePanelCommitReview(f.context, first, f.storage, receipt)
  expect(resumed.historyHead).toBeNull()
  expect(f.values.has(key)).toBeFalse()
})

test('commit notices use the viewing language without changing the message or requested Git action', async () => {
  const f = fixture()
  const review = await loadCommitReview(f.context)
  const subject = '修正 %{name} · {count}'
  const run = (action: CommitAction, locale: 'ja' | 'zh-CN') =>
    runCommitAction(f.context, review, action, subject, false, f.storage, locale)
  expect(await run('commit', 'ja')).toEqual({ notice: '変更をコミットしました' })
  expect(await run('both', 'zh-CN')).toEqual({ notice: '已提交并推送更改' })
  expect(await run('push', 'ja')).toEqual({ notice: '変更をプッシュしました' })
  expect(f.calls.filter(op => op.type === 'commit' || op.type === 'push')).toEqual([
    { type: 'commit', cwd: '/remote', message: subject, include_unstaged: false, push: false },
    { type: 'commit', cwd: '/remote', message: subject, include_unstaged: false, push: true },
    { type: 'push', cwd: '/remote' },
  ])
})

test('blank confirm reports an unavailable generator in the desktop language without starting Git', async () => {
  const f = fixture()
  const review = await loadCommitReview(f.context)
  await expect(runCommitAction({ ...f.context, task: null }, review, 'commit', '', false, f.storage, 'ja'))
    .rejects.toThrow('現在のエージェント CLI')
  expect(f.values.size).toBe(0)
  expect(f.calls.some(op => op.type === 'commit' || op.type === 'push')).toBe(false)
})

test('a lost push reply refreshes availability without retrying or replacing the commit review', async () => {
  const f = fixture()
  const review = await loadCommitReview(f.context)
  f.state.lost = true
  await expect(runCommitAction(f.context, review, 'push', '', false, f.storage))
    .rejects.toThrow('Check the remote')
  const original = f.state.next
  for (const change of [
    { can_push: false },
    { head: 'other' },
    { branch: 'another' },
    { origin_url: 'elsewhere' },
    { upstream: { name: 'origin/topic', ahead: 1, behind: 0 } },
  ]) {
    f.state.next = { ...original, ...change }
    const refreshed = await refreshPushAvailability(f.context, review, f.storage)
    expect(refreshed.counts.can_push).toBe(false)
    expect(refreshed.reviewed).toBe(review.reviewed)
  }
  f.state.next = { ...original, staged: [] }
  expect(await refreshPushAvailability(f.context, review, f.storage)).toBe(review)
  expect(f.calls.filter(op => op.type === 'push')).toHaveLength(1)
  expect(f.calls.some(op => op.type === 'commit')).toBe(false)
})

test('push refresh requires continuous ownership and a readable tip on legacy daemons', async () => {
  const f = legacyIndex()
  const review = await loadCommitReview(f.context)
  const refresh = async () => (await refreshPushAvailability(f.context, review, f.storage)).counts.can_push
  expect(await refresh()).toBe(true)
  f.state.afterHead = f.reconnect
  expect(await refresh()).toBe(false)
  f.state.afterHead = () => { throw new Error('unavailable') }
  expect(await refresh()).toBe(false)
  f.state.afterHead = () => { f.state.active = false }
  expect(await refresh()).toBe(false)
  f.state.active = true
  f.state.afterHead = () => { f.values.set('goddard.one.pending-commit:remote', 'unconfirmed') }
  expect(await refresh()).toBe(false)
  expect(f.calls.some(op => op.type === 'push')).toBe(false)
})

test('a receipt arriving during the last push inspection prevents publication', async () => {
  for (const operation of ['commit', 'sync']) {
    const f = fixture()
    const key = 'goddard.one.pending-' + operation + ':remote'
    f.state.afterInspect = () => { f.values.set(key, 'another attempt') }
    await expect(f.run('push')).rejects.toThrow()
    expect(f.calls.some(op => op.type === 'push')).toBe(false)
    expect(f.values.get(key)).toBe('another attempt')
  }
})

test('dialog refreshes task views after push, commit and a lost reply but skips generation', async () => {
  const f = fixture()
  f.context.task.id = 'task'
  let refreshes = 0
  subscribeWorkspaceInvalidation(f.context.client, 'task', () => refreshes++)
  await f.run('both', ' ')
  expect(refreshes).toBe(0)
  await f.run('push')
  expect(refreshes).toBe(1)
  await f.run('both')
  expect(refreshes).toBe(2)
  f.state.lost = true
  await expect(f.run('commit')).rejects.toThrow('Disconnected')
  expect(refreshes).toBe(3)
})

function panelPatch(source: 'staged' | 'unstaged' | 'uncommitted', patch = '-old\n+one\n') {
  return { data: { source, patch, numstat: '1\t1\tworking', completeContext: true } }
}

test('switching from Review to Git retains the patch guard for the panel and commit dialog', async () => {
  const f = fixture()
  const context = f.context
  context.task.id = 'task'
  const first = taskCommitReviews(undefined, 'local:task', 'topic', context)
  first.reviews.current = [panelPatch('staged', '-old\n+two\n')]
  const saved = new Map([[first.scope, first]])
  pruneTaskReviews(saved, [{ scope: first.scope, kind: 'git' }])
  const next = taskCommitReviews(saved.get(first.scope), first.scope, 'topic', context)
  const reviews = matchingCommitReviews(next, context)!
  expect(reviews).toBe(first.reviews)
  const close = registerCommitReviews(context, reviews)
  try {
    const review = await loadCommitReview(context)
    await expect(
      preparePanelCommit(context, review, reviews.current, false, 'subject', () => {}),
    ).rejects.toThrow('since review')
    await expect(
      runCommitAction(context, review, 'both', 'subject', false, f.storage),
    ).rejects.toThrow('since review')
    expect(f.calls.some(op => ['generateCommitMessage', 'commit', 'push'].includes(op.type))).toBe(false)
    expect(f.values.size).toBe(0)

    reviews.current = rememberCommitReview(reviews.current, panelPatch('staged'))
    await runCommitAction(context, review, 'commit', 'subject', false, f.storage)
    expect(f.calls.filter(op => op.type === 'commit')).toHaveLength(1)
    expect(first.reviews.current).toEqual([])
  } finally {
    close()
  }
})

test('parked patches belong only to live review tabs on the original client and checkout', () => {
  const { context } = fixture()
  context.task.id = 'task'
  const first = taskCommitReviews(undefined, 'local', 'topic', context)
  first.reviews.current = [panelPatch('staged')]
  for (const other of [
    { ...context, client: fixture().context.client },
    { ...context, checkout: '/other' },
    { ...context, task: { ...context.task, id: 'other' } },
    { ...context, task: { ...context.task, incognito: false } },
  ]) {
    expect(matchingCommitReviews(first, other)).toBeUndefined()
    expect(taskCommitReviews(first, 'local', 'topic', other).reviews.current).toEqual([])
  }
  expect(taskCommitReviews(first, 'local', 'rebased', context).reviews.current).toEqual([])
  const remote = taskCommitReviews(first, 'remote', 'topic', context)
  expect(remote.reviews.current).toEqual([])
  const saved = new Map([[first.scope, first], [remote.scope, remote]])
  pruneTaskReviews(saved, [{ scope: first.scope, kind: 'review' }, { scope: remote.scope, kind: 'files' }])
  expect(saved.get(first.scope)).toBe(first)
  expect(saved.has(remote.scope)).toBe(false)
  pruneTaskReviews(saved, [])
  expect(saved.size).toBe(0)
})

test('the commit dialog rejects edits made after panel review but before opening the dialog', async () => {
  for (const action of ['generate', 'commit', 'both'] as const) {
    for (const source of ['staged', 'unstaged', 'uncommitted'] as const) {
      const f = mixedChanges()
      const owner = { current: [panelPatch(source, '-old\n+two\n')] }
      const remove = registerCommitReviews(f.context, owner)
      try {
        const review = await loadCommitReview(f.context)
        await expect(
          runCommitAction(f.context, review, action, 'subject', true, f.storage),
        ).rejects.toThrow('since review')
        expect(f.values.size).toBe(0)
        expect(
          f.calls.some((op) => ['commit', 'push', 'generateCommitMessage'].includes(op.type)),
        ).toBe(false)
        expect(owner.current).toHaveLength(1)
      } finally {
        remove()
      }
    }
  }
})

test('combined project review supersedes a staged review only at the repository root', async () => {
  for (const action of ['generate', 'commit', 'both'] as const) {
    const f = mixedChanges()
    f.context.cwd = '/remote/project'
    const owner = { current: [panelPatch('uncommitted'), panelPatch('staged', '-old\n+two\n')] }
    const remove = registerCommitReviews(f.context, owner)
    try {
      const review = await loadCommitReview(f.context)
      await expect(
        runCommitAction(f.context, review, action, 'subject', true, f.storage),
      ).rejects.toThrow('since review')
      expect(f.values.size).toBe(0)
      expect(f.calls.some(op => ['commit', 'push', 'generateCommitMessage'].includes(op.type))).toBe(false)
    } finally {
      remove()
    }
  }
  const root = mixedChanges()
  const owner = { current: [panelPatch('uncommitted'), panelPatch('staged', '-old\n+two\n')] }
  const remove = registerCommitReviews(root.context, owner)
  try {
    const review = await loadCommitReview(root.context)
    await runCommitAction(root.context, review, 'commit', 'subject', true, root.storage)
    expect(root.calls.some(op => op.type === 'commit')).toBe(true)
  } finally {
    remove()
  }
})

test('unavailable repository identity retains staged checks after a combined review', async () => {
  const f = mixedChanges()
  f.state.repository = null
  const owner = { current: [panelPatch('uncommitted'), panelPatch('staged', '-old\n+two\n')] }
  const remove = registerCommitReviews(f.context, owner)
  try {
    const review = await loadCommitReview(f.context)
    await expect(
      runCommitAction(f.context, review, 'commit', 'subject', true, f.storage),
    ).rejects.toThrow('since review')
    expect(f.values.size).toBe(0)
    expect(f.calls.some(op => op.type === 'commit')).toBe(false)
  } finally {
    remove()
  }
})

test('mixed dialog commits check both ranges and staged-only commits retain working reviews', async () => {
  const f = mixedChanges()
  const working = panelPatch('unstaged')
  const owner = { current: [working, panelPatch('staged')] }
  const remove = registerCommitReviews(f.context, owner)
  try {
    const review = await loadCommitReview(f.context)
    await runCommitAction(f.context, review, 'commit', 'staged', false, f.storage)
    expect(owner.current).toEqual([working])
    owner.current = [working, panelPatch('staged', 'other')]
    await expect(
      runCommitAction(f.context, review, 'both', 'all', true, f.storage),
    ).rejects.toThrow('since review')
    owner.current = [working, panelPatch('staged')]
    await runCommitAction(f.context, review, 'both', 'all', true, f.storage)
    expect(owner.current).toEqual([])
  } finally {
    remove()
  }
})

test('the dialog stops when the active review changes during the final checkout read', async () => {
  const f = fixture()
  const owner = { current: [panelPatch('staged')] }
  const remove = registerCommitReviews(f.context, owner)
  f.state.afterInspect = () => {
    owner.current = [panelPatch('staged', 'different')]
  }
  try {
    await expect(f.run('commit')).rejects.toThrow('review changed')
    expect(f.values.size).toBe(0)
    expect(f.calls.some((op) => op.type === 'commit')).toBe(false)
  } finally {
    remove()
  }
})

test('panel review ownership is scoped to the client, checkout, task and privacy', () => {
  const { context } = fixture()
  context.task.id = 'task'
  const owner = { current: [panelPatch('staged')] }
  const remove = registerCommitReviews(context, owner)
  expect(mountedCommitReviews(context)).toBe(owner)
  expect(mountedCommitReviews({ ...context, client: fixture().context.client })).toBeUndefined()
  expect(mountedCommitReviews({ ...context, checkout: 'elsewhere' })).toBeUndefined()
  expect(mountedCommitReviews({ ...context, task: null })).toBeUndefined()
  expect(
    mountedCommitReviews({ ...context, task: { id: 'another', incognito: true } }),
  ).toBeUndefined()
  expect(
    mountedCommitReviews({ ...context, task: { id: 'task', incognito: false } }),
  ).toBeUndefined()
  const next = { current: [] }
  const close = registerCommitReviews(context, next)
  remove()
  expect(mountedCommitReviews(context)).toBe(next)
  close()
  expect(mountedCommitReviews(context)).toBeUndefined()
})

test('generation stops on review replacement and drops replies from an interrupted checkout', async () => {
  const f = fixture()
  const owner = { current: [panelPatch('staged')] }
  const remove = registerCommitReviews(f.context, owner)
  try {
    f.state.afterProbe = () => {
      owner.current = [panelPatch('staged')]
    }
    await expect(f.run('generate')).rejects.toThrow('review changed')
    expect(f.calls.some((op) => op.type === 'generateCommitMessage')).toBe(false)
    f.state.afterProbe = () => {}
    f.state.afterGeneration = f.reconnect
    await expect(f.run('generate')).rejects.toThrow('checkout changed')
    expect(f.values.size).toBe(0)
  } finally {
    remove()
  }
})

test('provider lookup cannot authorize a different staged revision in either commit surface', async () => {
  for (const surface of ['dialog', 'panel']) {
    const f = fixture()
    const review = await loadCommitReview(f.context)
    f.state.afterProbe = () => {
      f.state.next = { ...f.state.next, staged_revision: 'changed' }
    }
    let refreshed = false
    const pending =
      surface === 'dialog'
        ? runCommitAction(f.context, review, 'generate', '', false, f.storage)
        : preparePanelCommit(f.context, review, [], false, '', () => {
            refreshed = true
          })
    await expect(pending).rejects.toThrow(
      surface === 'dialog' ? 'checkout changed' : 'Could not confirm',
    )
    expect(refreshed).toBe(surface === 'panel')
    expect(f.calls.some((op) => op.type === 'generateCommitMessage')).toBe(false)
    expect(f.values.size).toBe(0)
  }
})

test('panel checks the working patch before and after generating the Commit All subject', async () => {
  for (const changed of ['before', 'during', 'never']) {
    const f = mixedChanges()
    f.state.next = { ...f.state.next, staged: [] }
    f.state.staged = false
    const review = await loadCommitReview(f.context)
    f.calls.length = 0
    const edit = () => {
      f.state.patch = '-old\n+two\n'
    }
    if (changed === 'before') edit()
    if (changed === 'during') f.state.afterGeneration = edit
    const pending = preparePanelCommit(f.context, review, [], true, ' ', () => {})
    if (changed === 'never') {
      expect(await pending).toEqual({ subject: 'generated subject', headBefore: 'abc' })
    } else {
      await expect(pending).rejects.toThrow('Files changed since review')
    }
    expect(f.calls.filter((op) => op.type === 'generateCommitMessage')).toHaveLength(
      changed === 'before' ? 0 : 1,
    )
    expect(f.calls.filter((op) => op.type === 'collectReviewDiff')).toHaveLength(
      changed === 'before' ? 1 : 2,
    )
  }
})

test('typed panel commits validate once and generated commits reject stale reviews and sync changes', async () => {
  const f = fixture()
  const review = await loadCommitReview(f.context)
  f.calls.length = 0
  const typed = await preparePanelCommit(f.context, review, [], false, '  typed  ', () => {})
  expect(typed).toEqual({ subject: 'typed', headBefore: 'abc' })
  expect(f.calls.filter((op) => op.type === 'inspectGitPanel')).toHaveLength(1)
  await expect(
    preparePanelCommit(f.context, review, [panelPatch('staged', 'stale')], false, '', () => {}),
  ).rejects.toThrow('since review')
  expect(f.calls.some((op) => op.type === 'generateCommitMessage')).toBe(false)
  f.state.afterGeneration = () => {
    f.state.next = { ...f.state.next, upstream: { ...f.state.next.upstream!, behind: 1 } }
  }
  await expect(preparePanelCommit(f.context, review, [], false, '', () => {})).rejects.toThrow(
    'Could not confirm',
  )
})

test('changing a linked checkout in place during review prevents commit and push', async () => {
  for (const edit of [{ branch: 'other' }, { branch: null }, { borrowed: true }]) {
    const f = fixture()
    const workspace = { kind: 'worktree' as const, name: 'linked', path: '/remote', branch: 'topic', baseBranch: 'main' }
    const task = { id: 'task', project_id: 'p', workspace } as AgentSession
    const { matches } = captureTaskCheckout(task, '/repo')
    f.context.task = task
    f.context.current = () => matches(task, '/repo')
    f.state.afterHead = () => { Object.assign(workspace, edit) }
    await expect(f.run('both')).rejects.toThrow('changed')
    expect(f.calls.some(operation => operation.type === 'commit' || operation.type === 'push')).toBe(false)
    expect(f.values.size).toBe(0)
    workspace.baseBranch = 'release'
    expect(matches(task, '/repo', 'release')).toBe(false)
  }
})

test('an interrupted summary, legacy index or working patch never becomes a commit review', async () => {
  for (const interrupt of ['reconnect', 'operation', 'close']) {
    for (const phase of ['summary', 'staged', 'working']) {
      const f = mixedChanges()
      const change = () => {
        if (interrupt === 'reconnect') f.reconnect()
        else if (interrupt === 'operation') beginGitOperation(f.context.checkout)!()
        else f.state.active = false
      }
      if (phase === 'summary') f.state.afterInspect = change
      else {
        if (phase === 'staged') f.state.next = { ...f.state.next, staged_revision: undefined }
        f.state.afterPatch = change
      }
      await expect(loadCommitReview(f.context)).rejects.toThrow('checkout changed')
      expect(f.calls.filter(op => op.type === 'collectReviewDiff').map(op => op.source))
        .toEqual(phase === 'summary' ? [] : [phase === 'staged' ? 'staged' : 'unstaged'])
      expect(f.values.size).toBe(0)
      expect(f.connections.size).toBe(0)
    }
  }
})

test('only the live dialog owns its review across generation and commit dispatch', async () => {
  for (const interrupt of ['reconnect', 'operation', 'unmount']) {
    const f = fixture()
    let expired = 0
    const visit = watchCommitReview(f.context, () => expired++)
    await loadCommitReview(f.context)
    beginGitOperation('other-host')!()
    const finish = visit.begin('generate')!
    expect(visit.begin('commit')).toBeNull()
    finish()
    expect(visit.current()).toBeTrue()
    expect(expired).toBe(0)
    if (interrupt === 'reconnect') f.reconnect()
    if (interrupt === 'operation') beginGitOperation(f.context.checkout)!()
    if (interrupt === 'unmount') visit.stop()
    expect(visit.current()).toBeFalse()
    expect(visit.begin('both')).toBeNull()
    expect(visit.begin('push')).toBeNull()
    expect(pendingGitOperation(f.context.checkout)).toBeUndefined()
    expect(expired).toBe(interrupt === 'unmount' ? 0 : 1)
    visit.stop()
    expect(f.connections.size).toBe(0)
  }
})

test('a busy checkout cannot start a review and only a fresh dialog can acquire it later', async () => {
  const f = fixture()
  const finish = beginGitOperation(f.context.checkout)!
  const visit = watchCommitReview(f.context)
  try {
    await expect(loadCommitReview(f.context)).rejects.toThrow('checkout changed')
    expect(f.calls).toEqual([])
  } finally {
    finish()
  }
  expect(visit.begin('commit')).toBeNull()
  visit.stop()
  const reopened = watchCommitReview(f.context)
  const release = reopened.begin('commit')!
  reopened.stop()
  expect(pendingGitOperation(f.context.checkout)).toBeDefined()
  release()
  expect(f.connections.size).toBe(0)
})

test('a completed competing operation invalidates recovery reads without losing the receipt', async () => {
  for (const phase of ['history', 'dialog', 'panel']) {
    const f = fixture()
    const baseline = await loadCommitReview(f.context)
    const key = 'goddard.one.pending-commit:remote'
    const receipt = 'pending:original'
    f.values.set(key, receipt)
    const recovery = await loadCommitRecovery(f.context, receipt, f.storage)
    f.state.afterInspect = () => beginGitOperation(f.context.checkout)!()
    const pending = phase === 'history'
      ? loadCommitRecovery(f.context, receipt, f.storage)
      : phase === 'dialog'
        ? resumeCommitReview(f.context, recovery, f.storage, receipt)
        : resumePanelCommitReview(f.context, baseline, f.storage, receipt)
    await expect(pending).rejects.toThrow('changed')
    expect(f.values.get(key)).toBe(receipt)
    expect(f.connections.size).toBe(0)
    expect(f.calls.some(op => ['commit', 'push'].includes(op.type))).toBeFalse()
  }
})

test('repeated cleanup of a closed review leaves its replacement subscribed', () => {
  const f = fixture()
  const closed = watchCommitReview(f.context)
  closed.stop()
  const replacement = watchCommitReview(f.context)
  closed.stop()
  beginGitOperation(f.context.checkout)!()
  expect(replacement.current()).toBeFalse()
  replacement.stop()
  expect(f.connections.size).toBe(0)
})

test('panel can confirm history alongside an unchanged sync without unblocking mutations', async () => {
  const f = fixture()
  const baseline = await loadCommitReview(f.context)
  const key = 'goddard.one.pending-commit:remote'
  const sync = 'goddard.one.pending-sync:remote'
  const receipt = 'pending:commit'
  f.values.set(key, receipt)
  f.values.set(sync, 'pending:sync')
  const confirm = (shown: string | null) =>
    resumePanelCommitReview(f.context, baseline, f.storage, receipt, shown)
  await expect(confirm(null)).rejects.toThrow('changed')
  for (const replacement of [null, 'pending:other']) {
    const confirming = confirm('pending:sync')
    if (replacement === null) f.values.delete(sync)
    else f.values.set(sync, replacement)
    await expect(confirming).rejects.toThrow('changed')
    expect(f.values.get(key)).toBe(receipt)
    f.values.set(sync, 'pending:sync')
  }
  await confirm('pending:sync')
  expect(f.values.has(key)).toBeFalse()
  expect(f.values.get(sync)).toBe('pending:sync')
  for (const action of ['commit', 'push', 'both'] as const) {
    await expect(
      runCommitAction(f.context, baseline, action, 'Blocked', false, f.storage),
    ).rejects.toThrow('pending Git operations')
  }
  expect(f.calls.every(op => op.type.startsWith('inspect'))).toBeTrue()
})

test('terminal checkout drift blocks review, commit, push and recovery without touching receipts', async () => {
  const f = fixture()
  const context = { ...f.context, verifyRoot: async () => false }
  await expect(loadCommitReview(context)).rejects.toThrow('checkout changed')
  Object.assign(f.context, context)
  for (const action of ['commit', 'push', 'both'] as const)
    await expect(f.run(action)).rejects.toThrow('checkout changed')
  expect(f.values.size).toBe(0)
  f.values.set('goddard.one.pending-commit:remote', 'receipt')
  await expect(loadCommitRecovery(context, 'receipt', f.storage)).rejects.toThrow('checkout')
  expect(f.values.get('goddard.one.pending-commit:remote')).toBe('receipt')
  expect(f.calls).toEqual([])
})

test('standalone Git accepts typed messages without borrowing a task for generation', async () => {
  const f = fixture()
  const context = { ...f.context, task: null, base: null }
  const review = await loadCommitReview(context)
  expect(await preparePanelCommit(context, review, [], false, '  typed  ', () => {})).toEqual({
    subject: 'typed',
    headBefore: 'abc',
  })
  await expect(preparePanelCommit(context, review, [], false, '', () => {})).rejects.toThrow()
  expect(f.calls.some((op) => op.type === 'generateCommitMessage')).toBe(false)
})

test('standalone panel reviews protect palette commits without leaking to a task', async () => {
  const f = fixture()
  const context = { ...f.context, task: null, base: null }
  const panel = createTerminalGitDraft()
  const target = { daemon: 'local', cwd: context.cwd }
  const first = panel.resolve(target, context.cwd)
  first.current = { owner: 'pane', branch: 'topic', message: 'typed' }
  first.reviews.current = [panelPatch('staged', 'stale')]
  const unmount = registerCommitReviews(context, first.reviews)
  unmount()
  const { reviews: owner, current } = panel.resolve(target, context.cwd)
  const remove = registerCommitReviews(context, owner)
  try {
    expect(mountedCommitReviews(context)).toBe(owner)
    expect(mountedCommitReviews({ ...context, task: { id: 'task' } })).toBeUndefined()
    const review = await loadCommitReview(context)
    const message = gitTabMessage(current!, 'pane', review.reviewed.branch)
    expect(message).toBe('typed')
    await expect(
      runCommitAction(context, review, 'commit', message!, false, f.storage),
    ).rejects.toThrow('since review')
    expect(f.calls.some((op) => op.type === 'commit')).toBe(false)
    expect(f.values.size).toBe(0)
  } finally {
    remove()
  }
  expect(mountedCommitReviews(context)).toBeUndefined()
})

test('a nested terminal repository appearing during final review prevents commit and push', async () => {
  for (const action of ['commit', 'both', 'push'] as const) {
    const f = fixture()
    let sameRoot = true
    Object.assign(f.context, { verifyRoot: async () => sameRoot })
    f.state.afterInspect = () => { sameRoot = false }
    await expect(f.run(action)).rejects.toThrow('checkout changed')
    expect(f.calls.some(op => op.type === 'commit' || op.type === 'push')).toBe(false)
    expect(f.values.size).toBe(0)
  }
})

test('terminal panel stops a typed commit if the repository changes during history checks', async () => {
  const f = fixture()
  const review = await loadCommitReview(f.context)
  let sameRoot = true
  const context = { ...f.context, task: null, verifyRoot: async () => sameRoot }
  f.state.afterHead = () => { sameRoot = false }
  await expect(preparePanelCommit(context, review, [], false, 'typed', () => {}))
    .rejects.toThrow('checkout changed')
})

test('terminal recovery keeps the original receipt when the root changes during confirmation', async () => {
  for (const panel of [false, true]) {
    const f = fixture()
    const key = 'goddard.one.pending-commit:remote'
    f.values.set(key, 'receipt')
    const review = await loadCommitReview(f.context)
    const recovery = await loadCommitRecovery(f.context, 'receipt', f.storage)
    let sameRoot = true
    const context = { ...f.context, verifyRoot: async () => sameRoot }
    f.state.afterInspect = () => { sameRoot = false }
    await expect(panel
      ? resumePanelCommitReview(context, review, f.storage, 'receipt')
      : resumeCommitReview(context, recovery, f.storage, 'receipt'),
    ).rejects.toThrow('checkout changed')
    expect(f.values.get(key)).toBe('receipt')
  }
})
