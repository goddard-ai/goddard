import styles from './terminal-activity.style'

export function TerminalActivity({
  running,
  lastExit,
  unread = false,
}: {
  running: boolean
  lastExit: number | null
  unread?: boolean
}) {
  if (!running && (lastExit === null || lastExit === 0) && !unread) return null
  return (
    <span
      className={styles.icon}
      role="status"
      aria-label={
        running
          ? 'Command running'
          : lastExit != null && lastExit !== 0
            ? `Command failed with exit code ${lastExit}`
            : 'Unread command completion'
      }
    >
      {running ? (
        <svg
          className={styles.running}
          width="12"
          height="12"
          viewBox="0 0 24 24"
          fill="none"
          stroke="currentColor"
          strokeWidth="2.2"
          strokeLinecap="round"
          strokeLinejoin="round"
          aria-hidden="true"
        >
          <path d="M21 12a9 9 0 1 1-6.219-8.56" />
        </svg>
      ) : lastExit != null && lastExit !== 0 ? (
        <svg
          className={styles.failed}
          width="12"
          height="12"
          viewBox="0 0 24 24"
          fill="none"
          stroke="currentColor"
          strokeWidth="2.4"
          strokeLinecap="round"
          aria-hidden="true"
        >
          <path d="m6 6 12 12M18 6 6 18" />
        </svg>
      ) : (
        <span className={styles.unread} aria-hidden="true" />
      )}
    </span>
  )
}
