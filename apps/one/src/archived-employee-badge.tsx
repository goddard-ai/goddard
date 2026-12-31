import { useContext } from 'react'
import { DesktopLanguage, desktopText } from './desktop-language'
import { GitActionIcon } from './git-action-icon'
import { archivedEmployee } from './managed-chats'
import styles from './archived-employee-badge.style'

export function ArchivedEmployeeBadge({ task, bossProjectId }: {
  task: Parameters<typeof archivedEmployee>[0]
  bossProjectId?: string
}) {
  const locale = useContext(DesktopLanguage)
  if (!archivedEmployee(task, bossProjectId)) return null
  return (
    <span className={styles.badge}>
      <GitActionIcon name="archive" size={11} />
      {desktopText(locale, 'session.archived_chip')}
    </span>
  )
}
