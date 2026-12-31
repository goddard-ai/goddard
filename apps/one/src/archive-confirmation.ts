import { desktopText, type DesktopLocale } from './desktop-language'
import type { ArchiveWarning } from './task-archive'

export function archiveConfirmation({ task, busy, preview, sweep }: ArchiveWarning, locale: DesktopLocale) {
  const kind = sweep ? 'dormant' : 'archive'
  const name = task.title.trim() && task.title !== 'New task' ? task.title : task.auto_title
  const work = preview.files.length || preview.unpushed_commits.length
  const description = !busy ? 'description' : work ? 'description_busy_worktree' : 'description_busy'
  return {
    title: name?.trim() && name !== 'New task'
      ? desktopText(locale, `${kind}.confirm_title_named`, { name })
      : desktopText(locale, `${kind}.confirm_title`),
    description: desktopText(locale, `${kind}.confirm_${description}`),
  }
}
