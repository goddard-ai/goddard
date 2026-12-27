import type { AgentSession, ComposerDraft } from '@waku/client'
import { composerDraftTarget, isEmptyComposerDraft } from './composer-drafts'
import type { createComposerDraftStore } from './composer-draft-store'

export type ProjectDraftStore = ReturnType<typeof createComposerDraftStore>

// Both project triggers can start a transfer. Serialize by draft slot on
// its original host, including the async work before transferProjectDraft.
const switching = new WeakMap<ProjectDraftStore, Set<string>>()

export async function withDraftProjectSwitch(
  store: ProjectDraftStore,
  task: AgentSession,
  change: () => Promise<void>,
) {
  const key = composerDraftTarget(task, task.project_id).id
  const active = switching.get(store) ?? new Set<string>()
  if (active.has(key)) return
  switching.set(store, active)
  active.add(key)
  try {
    await change()
  } finally {
    active.delete(key)
  }
}

export function retargetDraft(task: AgentSession, projectId: string, git: boolean) {
  return {
    ...task,
    project_id: projectId,
    workspace:
      task.workspace?.kind === 'newWorktree' && git
        ? { kind: 'newWorktree' as const }
        : { kind: 'local' as const },
    workspace_move: null,
    workspace_moved_from: null,
  }
}

// Save the destination before clearing the source. A lost acknowledgement
// can leave two copies, but must never erase the user's only copy.
export async function transferProjectDraft(
  source: ProjectDraftStore,
  task: AgentSession,
  destination: ProjectDraftStore,
  next: AgentSession,
  current: () => boolean,
  open: () => boolean,
) {
  const from = composerDraftTarget(task, task.project_id)
  const to = composerDraftTarget(next, next.project_id)
  const slot = source.drafts[from.id]
  const original = slot?.version
  const check = () => {
    if (
      !current() ||
      source.drafts[from.id]?.version !== original ||
      source.sending[task.id] ||
      source.uncertain[task.id] ||
      destination.sending[next.id] ||
      destination.uncertain[next.id]
    )
      throw new Error('The draft changed. Choose the project again.')
  }
  check()
  if (
    ![source, destination].every((store) => store.status === 'ready' || store.status === 'disabled')
  )
    throw new Error('Wait for the project drafts to load.')
  const existing = destination.drafts[to.id]
  const copy =
    slot &&
    !isEmptyComposerDraft(slot.draft as ComposerDraft) &&
    (!existing || isEmptyComposerDraft(existing.draft as ComposerDraft)) &&
    !(source === destination && from.id === to.id)
  if (copy) {
    if (task.incognito && !next.incognito)
      throw new Error('Turn off incognito before moving this draft to a saved project.')
    if (
      source !== destination &&
      (slot.draft.attachments?.length || slot.draft.annotations?.length)
    )
      throw new Error(
        'Remove the attachments and annotations before moving this draft to another host.',
      )
    const draft = JSON.parse(JSON.stringify(slot.draft)) as ComposerDraft
    destination.edit(to, draft.text ?? '')
    destination.setAttachments(to, draft.attachments ?? [])
    destination.setAnnotations(to, draft.annotations ?? [])
    const version = destination.drafts[to.id]?.version
    await destination.save(to)
    check()
    if (
      destination.drafts[to.id]?.version !== version ||
      (!next.incognito && destination.status !== 'disabled' && destination.drafts[to.id]?.dirty)
    )
      throw new Error('The destination draft changed.')
  }
  if (!open()) throw new Error('Could not open the project draft.')
  if (
    copy &&
    original !== undefined &&
    (task.incognito || source.status === 'disabled' || destination.status === 'ready')
  )
    source.clearSubmitted(from, original)
  return !!copy
}
