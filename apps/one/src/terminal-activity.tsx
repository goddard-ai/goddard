import styles from './terminal-activity.style'

export function TerminalActivity({
  running,
  lastExit,
}: {
  running: boolean
  lastExit: number | null
}) {
  if (!running && (lastExit === null || lastExit === 0)) return null
  return (
    <span
      className={styles.icon}
      role="status"
      aria-label={running ? 'Command running' : `Command failed with exit code ${lastExit}`}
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
      ) : (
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
      )}
    </span>
  )
}
