import { expect, test } from 'bun:test'
import type { ReviewEntry, ReviewQueue, WakuClient, WorkspaceOperation } from '@waku/client'
import {
  applyReview,
  releaseRange,
  releaseConfirmation,
  reviewRows,
  reviewStatus,
} from './projects-review'
import { gitExperiments } from './daemon-settings'
import { desktopText } from './desktop-language'
import { gitShortcutProfile, gitShortcuts } from './git-shortcuts'

function entry(sha: string, patch: Partial<ReviewEntry> = {}): ReviewEntry {
  return {
    commit: {
      sha,
      short_sha: sha.slice(0, 7),
      subject: 'Update ' + sha[0],
      author: 'Alex',
      authored_at: 10,
      author_email: '',
      body: '',
      additions: 1,
      deletions: 0,
    },
    needsReview: true,
    approved: false,
    rejected: false,
    reverted: false,
    testPlans: [],
    reviews: [],
    ...patch,
  }
}
const auto = entry('a'.repeat(40), { approved: true, needsReview: false })
const approved = entry('b'.repeat(40), {
  approved: true,
  reviews: [{ reviewer: 'Reviewer', decision: 'approved', at: 1 }],
})
const pending = entry('c'.repeat(40), { testPlans: ['Verify one', 'Verify two'] })
const proposal: ReviewQueue = {
  entries: [auto, approved, pending],
  reviewBranch: 'dev',
  baseBranch: 'main',
  baseSha: '0'.repeat(40),
  frontier: approved.commit.sha,
  truncated: false,
}

function fixture(queue: ReviewQueue | null = proposal) {
  const operations: WorkspaceOperation[] = []
  const prompts: string[] = []
  const client = {
    connected: true,
    request: async ({ operation }: { operation: WorkspaceOperation }) => {
      operations.push(operation)
      return {
        type: 'workspace',
        result: {
          type: 'reviewQueue',
          queue: operation.type === 'reviewQueue' ? queue : { ...proposal, entries: [] },
        },
      }
    },
  } as unknown as WakuClient
  const release = async (prompt: string) => {
    prompts.push(prompt)
  }
  return { client, operations, prompts, release }
}

test('Review opt-in is searchable after acknowledgement and tab 4 accepts a profile binding', () => {
  for (const locale of ['en', 'ja', 'zh-CN'] as const) {
    const query = desktopText(locale, 'experiments.review_queue_title')
    expect(gitExperiments(query, false, locale)).toEqual([])
    expect(gitExperiments(query, true, locale)).toContain('reviewQueue')
  }
  const profile = new TextEncoder().encode(
    JSON.stringify({
      schema_version: 1,
      overrides: [
        {
          command_id: 'projects.tab.4',
          operation: 'add',
          context: 'ProjectsPage',
          sequence: [['cmd', 'alt', '4']],
        },
      ],
    }),
  ).buffer as ArrayBuffer
  const shortcuts = gitShortcuts(gitShortcutProfile('ProjectsPage', profile))
  expect(
    shortcuts.match(
      { key: '4', metaKey: true, altKey: true, ctrlKey: false, shiftKey: false },
      false,
      false,
    ),
  ).toBe('review')
})

test('Review preserves queue order and plan rows, matching author, subject and SHA prefix', () => {
  expect(reviewRows(proposal, '').map((row) => row.plan)).toEqual([
    undefined,
    undefined,
    undefined,
    'Verify one',
    'Verify two',
  ])
  for (const filter of [' CC ', 'update c'])
    expect(reviewRows(proposal, filter).map((row) => row.entry)).toEqual([pending, pending, pending])
  expect(reviewRows(proposal, 'alex')).toHaveLength(5)
  expect(reviewRows(proposal, 'Verify')).toHaveLength(0)
  expect(proposal.entries.map(reviewStatus)).toEqual(['auto', 'approved', 'needs_review'])
  expect(reviewStatus({ ...approved, reverted: true })).toBe('reverted')
  expect(reviewStatus({ ...pending, reverted: true, rejected: true })).toBe('rejected')
})

test('approve and reject recheck the exact checkout and send only the selected SHA', async () => {
  for (const type of ['reviewApprove', 'reviewReject'] as const) {
    const { client, operations, prompts, release } = fixture()
    const result = await applyReview(
      client,
      '/checkout',
      proposal,
      { type, sha: pending.commit.sha },
      () => true,
      release,
    )
    expect(operations).toEqual([
      { type: 'reviewQueue', cwd: '/checkout' },
      { type, cwd: '/checkout', sha: pending.commit.sha },
    ])
    expect(result.queue?.entries).toEqual([])
    expect(prompts).toEqual([])
  }
})

test('stale decisions and removed owners never push a note or revert', async () => {
  const action = { type: 'reviewReject' as const, sha: pending.commit.sha }
  for (const latest of [
    null,
    { ...proposal, reviewBranch: 'other' },
    { ...proposal, entries: [{ ...pending, approved: true }] },
  ]) {
    const { client, operations, release } = fixture(latest)
    expect((await applyReview(client, '/repo', proposal, action, () => true, release)).changed).toBe(
      true,
    )
    expect(operations).toHaveLength(1)
  }
  const { client, operations, release } = fixture()
  let valid = true
  const promise = applyReview(client, '/repo', proposal, action, () => valid, release)
  valid = false
  await expect(promise).rejects.toThrow('changed')
  expect(operations).toHaveLength(1)
})

test('release confirmation names every approved commit and starts one task pinned to the prefix, without direct promotion', async () => {
  const plan = releaseRange(proposal)!
  const detail = releaseConfirmation(plan, 'en')
  expect(detail).toContain('aaaaaaa Update a — Auto-approved')
  expect(detail).toContain('bbbbbbb Update b — Reviewer')
  expect(detail).not.toContain('Update c')
  const { client, operations, prompts, release } = fixture()
  await applyReview(client, '/repo', proposal, { type: 'release' }, () => true, release)
  expect(operations).toEqual([{ type: 'reviewQueue', cwd: '/repo' }])
  expect(prompts).toHaveLength(1)
  expect(prompts[0]).toContain(proposal.baseSha + '..' + approved.commit.sha + ' on dev, targeting main')
  expect(prompts[0]).not.toContain(pending.commit.sha)
})

test('a missing, truncated, changed or newly rejected prefix cannot launch a release', async () => {
  for (const latest of [
    null,
    { ...proposal, truncated: true },
    { ...proposal, baseSha: null },
    { ...proposal, baseSha: '9'.repeat(40) },
    { ...proposal, baseBranch: 'stable' },
    { ...proposal, frontier: auto.commit.sha },
    { ...proposal, frontier: pending.commit.sha },
    { ...proposal, entries: [auto, { ...approved, rejected: true }] },
  ]) {
    const { client, release, prompts } = fixture(latest)
    expect(
      (await applyReview(client, '/repo', proposal, { type: 'release' }, () => true, release)).changed,
    ).toBe(true)
    expect(prompts).toEqual([])
  }
})
