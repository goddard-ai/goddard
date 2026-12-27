import styles from './git-action-icon.style'
import type { CommitAction } from './git-dialog-actions'

export function GitActionIcon({
  name,
  size = 15,
}: {
  name: CommitAction | 'branch' | 'check' | 'loading' | 'sync' | 'down' | 'close' | 'copy'
  size?: number
}) {
  return (
    <svg
      className={name === 'loading' ? styles.loading : undefined}
      width={size}
      height={size}
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="2"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      {name === 'close' ? (
        <path d="M18 6 6 18M6 6l12 12" />
      ) : name === 'copy' ? (
        <>
          <rect x="8" y="8" width="14" height="14" rx="2" />
          <path d="M16 8V4a2 2 0 0 0-2-2H4a2 2 0 0 0-2 2v10a2 2 0 0 0 2 2h4" />
        </>
      ) : name === 'branch' ? (
        <>
          <path d="M6 3v12m12-6a9 9 0 0 1-9 9" />
          <circle cx="18" cy="6" r="3" />
          <circle cx="6" cy="18" r="3" />
        </>
      ) : name === 'check' ? (
        <path d="M20 6 9 17l-5-5" />
      ) : name === 'generate' ? (
        <path d="M12 2c1.5 7 3 8.5 10 10-7 1.5-8.5 3-10 10-1.5-7-3-8.5-10-10 7-1.5 8.5-3 10-10Z" />
      ) : name === 'commit' ? (
        <>
          <circle cx="12" cy="12" r="4" />
          <path d="M2 12h6m8 0h6" />
        </>
      ) : name === 'sync' ? (
        <path d="M3 12a9 9 0 1 1 9 9 9 9 0 0 1-6.36-2.64M21 3v9h-9" />
      ) : name === 'down' ? (
        <path d="M12 5v14m-7-7 7 7 7-7" />
      ) : name === 'loading' ? (
        <path d="M21 12a9 9 0 1 1-9-9" />
      ) : (
        <path d="M6 18a5 5 0 0 1-.5-9.93A7 7 0 0 1 19 9a4.5 4.5 0 0 1 0 9M12 22V11m-4 4 4-4 4 4" />
      )}
    </svg>
  )
}
