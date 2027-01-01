import type { ReviewTarget } from './workspace-review-data'
import type { GitFileChange, GitPanelSnapshot } from '@waku/client'
import { desktopText, type DesktopLocale } from './desktop-language'

type ChangeSection = {
  staged: boolean
  label: 'git_panel.changes' | 'git_panel.staged'
  heading: boolean
  files: GitFileChange[]
}

// A partially staged path belongs to both sections. Keep the daemon's order
// within each one, with the working copy above the index as on desktop.
export function changeSections({
  staged,
  unstaged,
}: Pick<GitPanelSnapshot, 'staged' | 'unstaged'>) {
  const sections: ChangeSection[] = []
  if (unstaged.length)
    sections.push({
      staged: false,
      label: 'git_panel.changes',
      heading: !!staged.length,
      files: unstaged,
    })
  if (staged.length)
    sections.push({ staged: true, label: 'git_panel.staged', heading: true, files: staged })
  return sections
}

export function changeStatus(status: string) {
  switch (status[0]) {
    case 'A':
    case '?':
      return 'added'
    case 'D':
      return 'deleted'
    case 'C':
    case 'R':
      return 'moved'
    default:
      return 'modified'
  }
}

export function discardPrompt(
  locale: DesktopLocale,
  { path, deletesFile }: { path: string; deletesFile: boolean },
) {
  return {
    title: desktopText(
      locale,
      deletesFile ? 'git_panel.discard_untracked_title' : 'git_panel.discard_title',
    ),
    description: desktopText(
      locale,
      deletesFile ? 'git_panel.discard_untracked_description' : 'git_panel.discard_description',
      { path },
    ),
    confirm: desktopText(
      locale,
      deletesFile ? 'git_panel.discard_untracked_confirm' : 'git_panel.discard_confirm',
    ),
  }
}

export type ChangeFocus = {
  from: Element | null
  destination: 'review' | ReviewTarget | null
}

export function changeFocusTarget(
  { from, destination }: ChangeFocus,
  panel: HTMLElement,
  reviewButton: HTMLElement | null,
  active: Element | null,
) {
  // A delayed status reply must never pull focus back from another control.
  if (active && active !== from && active !== panel) return null
  if (destination === 'review') return panel
  if (!destination) return reviewButton

  // Compare paths as data, never as selectors. A partially staged file has
  // two controls, and either one may disappear when the index changes.
  let other: HTMLElement | null = null
  for (const control of panel.querySelectorAll('[data-git-change]')) {
    if (control.getAttribute('data-git-change') !== destination.path) continue
    if (control.getAttribute('data-staged') === String(destination.source === 'staged')) return control
    other = control
  }
  return other ?? reviewButton
}
