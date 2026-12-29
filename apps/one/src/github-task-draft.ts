import type { AgentSession } from '@waku/client'
import type { createComposerDraftStore } from './composer-draft-store'
import { composerDraftTarget } from './composer-drafts'
import type { InboxDetail } from './github-inbox-detail-data'

export function githubTaskPrompt(item: InboxDetail, fixChecks: boolean) {
  return githubSummaryPrompt(item.kind, item.detail.summary, fixChecks)
}

export function githubSummaryPrompt(
  type: InboxDetail['kind'],
  { number, title, url }: { number: number; title: string; url: string },
  fixChecks = false,
) {
  const kind = type === 'issue' ? 'issue' : 'pull request'
  const prefix = fixChecks ? 'Fix the failing checks on' : 'Work on'
  return `${prefix} ${kind} #${number}: ${title}\n${url}`
}

/** Seed only an empty new-task draft, preserving existing text and attachments. */
export function seedGithubTaskDraft(
  store: ReturnType<typeof createComposerDraftStore>,
  task: Pick<AgentSession, 'id' | 'project_id' | 'incognito'>,
  prompt: string,
) {
  if (!['ready', 'disabled'].includes(store.status))
    throw new Error('The project draft is still loading.')
  const target = composerDraftTarget(task, task.project_id)
  if ((store.drafts[target.id]?.draft.text ?? '').trim()) return
  store.edit(target, prompt)
  void store.save(target).catch(() => {})
}

/** Fix keeps an existing draft as a trailing addendum, as the desktop does. */
export function seedGithubFixDraft(
  store: ReturnType<typeof createComposerDraftStore>,
  task: Pick<AgentSession, 'id' | 'project_id' | 'incognito'>,
  prompt: string,
) {
  if (!['ready', 'disabled'].includes(store.status))
    throw new Error('The project draft is still loading.')
  const target = composerDraftTarget(task, task.project_id)
  const existing = store.drafts[target.id]?.draft.text ?? ''
  store.edit(target, existing.trim() ? `${prompt}\n\n${existing.trimEnd()}` : prompt)
  void store.save(target).catch(() => {})
}

export function seedExistingGithubFixDraft(
  store: ReturnType<typeof createComposerDraftStore>,
  task: AgentSession,
  prompt: string,
) {
  if (!['ready', 'disabled'].includes(store.status)) throw new Error('The task draft is still loading.')
  const target = composerDraftTarget(task)
  const existing = store.drafts[target.id]?.draft.text ?? ''
  store.edit(target, existing.trim() ? `${prompt}\n\n${existing.trimEnd()}` : prompt)
  void store.save(target).catch(() => {})
}
