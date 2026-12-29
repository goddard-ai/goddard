import type { ReviewEntry, ReviewQueue, WakuClient } from '@waku/client'
import { desktopText, type DesktopLocale } from './desktop-language'

export function reviewStatus(entry: ReviewEntry) {
  if (entry.rejected) return 'rejected'
  if (entry.reverted) return 'reverted'
  if (entry.approved) return entry.needsReview ? 'approved' : 'auto'
  return 'needs_review'
}

export function reviewRows(queue: ReviewQueue, filter: string) {
  const term = filter.trim().toLowerCase()
  return queue.entries
    .filter(
      ({ commit }) =>
        !term ||
        commit.subject.toLowerCase().includes(term) ||
        commit.author.toLowerCase().includes(term) ||
        commit.sha.startsWith(term),
    )
    .flatMap((entry) => [
      { entry, key: entry.commit.sha, plan: undefined as string | undefined },
      ...entry.testPlans.map((plan, index) => ({ entry, key: entry.commit.sha + '/' + index, plan })),
    ])
}

export function releaseRange(queue: ReviewQueue) {
  const end = queue.entries.findIndex((entry) => entry.commit.sha === queue.frontier)
  if (queue.truncated || end < 0 || !queue.baseSha || !queue.frontier) return
  const entries = queue.entries.slice(0, end + 1)
  if (entries.some((entry) => !entry.reverted && (!entry.approved || entry.rejected))) return
  return {
    range: queue.baseSha + '..' + queue.frontier,
    base: queue.baseBranch ?? 'main',
    branch: queue.reviewBranch || 'dev',
    entries,
  }
}

export function releaseConfirmation(
  plan: NonNullable<ReturnType<typeof releaseRange>>,
  locale: DesktopLocale,
) {
  const commits = plan.entries.map((entry) => {
    const reviewers = entry.reviews
      .filter((record) => record.decision === 'approved')
      .map((record) => record.reviewer)
    const status = entry.reverted
      ? desktopText(locale, 'projects.review_reverted')
      : reviewers.join(', ') || desktopText(locale, 'projects.review_auto')
    return entry.commit.short_sha + ' ' + entry.commit.subject + ' — ' + status
  })
  return (
    desktopText(locale, 'projects.review_release_range', { range: plan.range }) +
    '\n\n' +
    commits.join('\n')
  )
}

export type ReviewAction = { type: 'reviewApprove' | 'reviewReject'; sha: string } | { type: 'release' }

export async function readReview(
  client: WakuClient,
  cwd: string,
  decision?: Exclude<ReviewAction, { type: 'release' }>,
) {
  const response = await client.request({
    type: 'workspace',
    operation: decision ? { ...decision, cwd } : { type: 'reviewQueue', cwd },
  })
  if (response.type !== 'workspace' || response.result.type !== 'reviewQueue')
    throw Error('Could not read the review queue.')
  return response.result.queue
}

export async function applyReview(
  client: WakuClient,
  cwd: string,
  expected: ReviewQueue,
  action: ReviewAction,
  current: () => boolean,
  release: (prompt: string) => Promise<void>,
) {
  const check = () => {
    if (!client.connected || !current()) throw Error('The project or daemon connection changed.')
  }
  check()
  const queue = await readReview(client, cwd)
  check()
  if (!queue || queue.reviewBranch !== expected.reviewBranch) return { queue, changed: true }
  if (action.type === 'release') {
    const old = releaseRange(expected)
    const next = releaseRange(queue)
    if (
      !old ||
      !next ||
      old.range !== next.range ||
      old.base !== next.base ||
      JSON.stringify(old.entries.map((e) => e.commit.sha)) !==
        JSON.stringify(next.entries.map((e) => e.commit.sha))
    )
      return { queue, changed: true }
    const { range, branch, base } = next
    await release(
      `Cut a release. Check the repository instructions first. If the release procedure is unclear, ask me.\n\nThe approved fast-forward range is ${range} on ${branch}, targeting ${base}. Use exactly this range when advancing ${base}; do not include later ${branch} commits. Recheck ancestry and approvals before changing branches or pushing.`,
    )
    return { queue, changed: false }
  }
  const entry = queue.entries.find((e) => e.commit.sha === action.sha)
  const previous = expected.entries.find((e) => e.commit.sha === action.sha)
  if (
    !entry ||
    !previous ||
    reviewStatus(previous) !== reviewStatus(entry) ||
    (reviewStatus(entry) !== 'needs_review' &&
      !(action.type === 'reviewApprove' ? entry.rejected : entry.approved))
  )
    return { queue, changed: true }
  return { queue: await readReview(client, cwd, action), changed: false }
}
