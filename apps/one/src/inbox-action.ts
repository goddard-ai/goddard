import { actionJournal } from './action-journal'
import type { AgentSession, NotificationThread, PullRequestSummary, WakuClient } from '@waku/client'
import { routingReady } from './auto-route'
import { cachedTaskPullRequests } from './sidebar-pull-request'
import { pullRequestNotificationKey } from './github-notification-key'
import { automaticAllowed, suggestions } from './suggestion-settings'
import { suggestedPrompts } from './suggested-prompts'
import { nextPrompt, predictionQueue, recentActions, type DispatchAutomatic } from './next-action'
import { checkoutSignals } from './git-suggestions'

export function inboxCandidate(thread: NotificationThread) {
  if (!thread.unread || thread.subjectType !== 'pullRequest' || thread.number == null) return
  switch (thread.reason) {
    case 'ciActivity':
      return 'fix-ci'
    case 'comment':
    case 'author':
    case 'subscribed':
    case 'mention':
      return 'address-review'
  }
}
type Candidate = NonNullable<ReturnType<typeof inboxCandidate>>
function eligible(task: AgentSession) {
  return (
    task.archived_at == null &&
    !task.boss_managed &&
    !task.incognito &&
    !task.planning &&
    task.status === 'idle' &&
    !task.queued_messages?.length
  )
}
function key(thread: NotificationThread) {
  return JSON.stringify([thread.id, thread.updatedAt])
}
function matches(thread: NotificationThread, summary: PullRequestSummary) {
  return pullRequestNotificationKey(summary.url) === thread.repo.toLowerCase() + '#' + thread.number
}
function owned(client: WakuClient, task: AgentSession, thread: NotificationThread) {
  const badge = cachedTaskPullRequests(client, task)?.badge
  if (badge) return [badge.primary, ...badge.additional].find((item) => matches(thread, item))
}
function question(candidate: Candidate) {
  return {
    type: 'choice' as const,
    instructions:
      "A GitHub notification just fired for the pull request this coding session opened. Decide whether offering the user a one-tap follow-up prompt right now would help — a chip that sends the canned prompt named by the option to this session's agent. Offer it only when the notification plausibly needs the user's action here and recentActions do not show it already handled; choose `ignore` for FYI-level, stale, or resolved activity.",
    criteria: {
      [candidate]:
        candidate === 'fix-ci'
          ? 'Offer a chip labeled "Fix CI" that asks the agent to fix the failing checks on the pull request'
          : 'Offer a chip labeled "Address review" that asks the agent to address the review comments on the pull request',
      ignore: 'Offer nothing — the notification needs no action in this session',
    },
  }
}
function stateFor(
  client: WakuClient,
  task: AgentSession,
  thread: NotificationThread,
  summary: PullRequestSummary,
) {
  const { repo, title, reason, url, updatedAt } = thread
  const explicit = task.title?.trim()
  return {
    session: {
      title: explicit && explicit !== 'New task' ? explicit : task.auto_title?.trim() || 'New task',
    },
    notification: { repo, title, reason, url: url ?? null, updatedAt },
    pullRequest: {
      number: summary.number,
      title: summary.title,
      url: summary.url,
      state: summary.state,
      isDraft: summary.isDraft,
      reviewDecision: summary.reviewDecision ?? null,
      checkStatus: summary.checkStatus ?? null,
    },
    recentActions: recentActions(client),
  }
}

// Resolve deferred activity on selection. Use only the newest matching thread,
// including when a poll lists older unread activity below an already seen item.
export function inboxActions(
  client: WakuClient,
  tasks: () => readonly AgentSession[],
  threads: () => readonly NotificationThread[],
) {
  const seen = new Map<string, number>()
  const pending = new Set<string>()
  let generation = 0
  function newest(task: AgentSession) {
    const saved = cachedTaskPullRequests(client, task)
    if (!saved) return
    const checkout = checkoutSignals(client)[task.id]
    if (checkout && (checkout.cwd !== saved.cwd || checkout.branch !== saved.branch)) return
    let newest: NotificationThread | undefined
    for (const thread of threads()) {
      if (
        !inboxCandidate(thread) ||
        !owned(client, task, thread) ||
        (newest && newest.updatedAt >= thread.updatedAt)
      )
        continue
      const owner = tasks().find(
        (other) => other.archived_at == null && owned(client, other, thread),
      )
      if (owner?.id === task.id) newest = thread
    }
    return newest
  }
  function clear() {
    generation++
    pending.clear()
    for (const [id, ticket] of Object.entries(predictionQueue(client)))
      if (ticket?.notification) delete predictionQueue(client)[id]
  }
  async function claim(task: AgentSession, current: () => boolean, dispatch: DispatchAutomatic) {
    // Optimistic Mark Done removes a thread until the daemon confirms it.
    // Retain the revision across rollback so it cannot auto-send twice.
    const queue = predictionQueue(client)
    const existing = queue[task.id]
    const thread = eligible(task) && suggestions.state.enabled ? newest(task) : undefined
    if (existing?.notification && (!thread || key(thread) !== existing.notification))
      delete queue[task.id]
    if (!thread || !client.connected || !current()) return
    const candidate = inboxCandidate(thread)
    const event = key(thread)
    if (!candidate || pending.has(event) || (seen.get(thread.id) ?? -1) >= thread.updatedAt) return
    const initialCheckout = checkoutSignals(client)[task.id]
    const initial = cachedTaskPullRequests(client, task)
    const summary = owned(client, task, thread)
    if (!summary || !initial) return
    const version = generation
    const journal = actionJournal(client)
    const last = journal.latest(task.id)
    const threshold = suggestions.state.automatic[candidate]
    const template = suggestedPrompts.state.overrides[candidate]
    const valid = () => {
      if (
        version !== generation ||
        !current() ||
        !client.connected ||
        !suggestions.state.enabled ||
        journal.latest(task.id) !== last
      )
        return false
      if (initialCheckout && checkoutSignals(client)[task.id] !== initialCheckout) return false
      const selected = tasks().find((t) => t.id === task.id)
      if (!selected || !eligible(selected) || cachedTaskPullRequests(client, selected) !== initial)
        return false
      const latest = newest(selected)
      return !!latest && key(latest) === event
    }
    pending.add(event)
    try {
      const config = await client.request({ type: 'getSettings' })
      if (!valid() || config.type !== 'settings' || !routingReady(config.settings)) return
      seen.set(thread.id, thread.updatedAt)
      const suggestion = question(candidate)
      const reply = await client.request(
        {
          type: 'evaluate',
          feature: 'inbox-action',
          timeoutSecs: null,
          state: stateFor(client, task, thread, summary),
          questions: { suggestion },
        },
        task.id,
      )
      if (!valid() || reply.type !== 'evaluation') return
      const answer = reply.evaluation.answers.suggestion
      const predictionId = journal.predict(task.id, answer, { notification: thread.id })
      if (
        answer?.type !== 'choice' ||
        nextPrompt(
          answer,
          suggestion.criteria,
          suggestions.state.fast,
          suggestions.state.disabled,
        ) !== candidate
      )
        return
      const probability = answer.probabilities[candidate] ?? 0
      const allow = () =>
        automaticAllowed(suggestions.state, candidate, probability) &&
        threshold === suggestions.state.automatic[candidate] &&
        template === suggestedPrompts.state.overrides[candidate] &&
        (last?.at ?? 0) <= thread.updatedAt
      const recheck = allow()
      if (recheck) {
        // The sidebar can be minutes old. Reconfirm ownership before automatic sends.
        const branch = await client.request({
          type: 'workspace',
          operation: { type: 'inspectBranchMetadata', cwd: initial.cwd, identity_only: true },
        })
        if (
          !valid() ||
          branch.type !== 'workspace' ||
          branch.result.type !== 'branchMetadata' ||
          branch.result.snapshot?.current !== initial.branch
        )
          return
        const prs = await client.request({
          type: 'workspace',
          operation: { type: 'listPullRequests', cwd: initial.cwd, head_branch: initial.branch },
        })
        if (
          !valid() ||
          prs.type !== 'workspace' ||
          prs.result.type !== 'pullRequests' ||
          !prs.result.entries?.some((pr) => matches(thread, pr) && pr.state === 'open')
        )
          return
      }
      const hydrated = await client.request({ type: 'hydrateSession', sessionId: task.id })
      if (!valid() || hydrated.type !== 'session' || hydrated.session?.id !== task.id) return
      const fresh = hydrated.session
      if (
        !eligible(fresh) ||
        fresh.project_id !== task.project_id ||
        (fresh.history_generation ?? 0) !== (task.history_generation ?? 0) ||
        JSON.stringify(fresh.workspace) !== JSON.stringify(task.workspace)
      )
        return
      const turn = fresh.turns.at(-1)?.id
      if (!turn) return
      if (suggestions.state.disabled.includes(candidate)) return
      queue[task.id] = {
        turn,
        started: true,
        pick: candidate,
        notification: event,
        predictionId,
        cwd: initial.cwd,
        branch: initial.branch,
      }
      journal.attach(predictionId, queue[task.id]!)
      if (recheck && allow() && dispatch(candidate, turn)) {
        journal.adopt(predictionId)
        if (queue[task.id]?.notification === event) delete queue[task.id]
      }
    } catch {
      // Inbox follow-ups are optional. Preserve the ordinary composer on failure.
    } finally {
      if (version === generation) pending.delete(event)
    }
  }
  return { claim, clear }
}
