import { desktopText, type DesktopLocale } from './desktop-language'
import type { AgentSession, WakuClient } from '@waku/client'
import type { createComposerDraftStore } from './composer-draft-store'
import type { PaletteGit } from './palette-git'

type Drafts = Pick<ReturnType<typeof createComposerDraftStore>, 'drafts' | 'edit' | 'save'>

// An exact local command never becomes a provider prompt, even on a stale submit event.
export function consumeLandSubmission(
  text: string,
  store: Drafts,
  target: Parameters<Drafts['edit']>[0],
  version: number,
  run: () => void,
) {
  if (text.trim() !== '/land') return false
  const slot = store.drafts[target.id]
  if (!slot || slot.version !== version || slot.draft.text !== text) return true
  store.edit(target, '')
  void store.save(target).catch(() => {})
  run()
  return true
}

export function dispatchComposerLand(
  task: AgentSession,
  client: WakuClient,
  owner: PaletteGit['land'],
  notify: (text: string) => void,
  locale: DesktopLocale = 'en',
) {
  const workspace = task.workspace
  if (workspace?.kind !== 'worktree') {
    notify(desktopText(locale, 'git_panel.land_local_checkout'))
    return
  }
  if (
    workspace.adoptedBy ||
    !owner ||
    owner.client !== client ||
    owner.taskId !== task.id ||
    owner.cwd !== workspace.path ||
    owner.base !== (workspace.baseBranch ?? null) ||
    !owner.current()
  ) {
    notify('Check the selected worktree and pending Git operations before landing.')
    return
  }
  void owner.run()
}
