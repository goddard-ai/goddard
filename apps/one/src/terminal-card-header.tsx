import { createButton } from 'onyxia/pandacss'
import type { WakuClient } from '@waku/client'
import { useEffect, useState } from 'react'
import {
  terminalCardLocation,
  watchTerminalPackage,
  watchTerminalRepository,
  type TerminalRepository,
  type TerminalPackageInfo,
} from './terminal-card'
import styles from './terminal-card-header.style'
const Button = createButton(styles.button)
export function TerminalCardHeader({
  title,
  actions,
  client,
  cwd,
  projects,
  armed,
  expand,
  dismiss,
}: {
  title: string
  actions: React.ReactNode
  client: WakuClient
  cwd: string
  projects: readonly { path: string; name: string }[]
  armed: boolean
  expand: () => void
  dismiss: () => void
}) {
  const [repository, setRepository] = useState<{
    client: WakuClient
    cwd: string
    value: TerminalRepository | null
  } | null>(null)
  const [packageName, setPackageName] = useState<{
    client: WakuClient
    cwd: string
    name: TerminalPackageInfo | null
  } | null>(null)
  useEffect(
    () => watchTerminalRepository(client, cwd, (value) => setRepository({ client, cwd, value })),
    [client, cwd],
  )
  useEffect(
    () => watchTerminalPackage(client, cwd, (name) => setPackageName({ client, cwd, name })),
    [client, cwd],
  )
  const location = terminalCardLocation(
    cwd,
    projects,
    repository?.client === client && repository.cwd === cwd
      ? (repository.value?.root ?? null)
      : null,
  )
  const worktree =
    repository?.client === client && repository.cwd === cwd ? repository.value?.name : null
  const showWorktree = worktree && worktree !== cwd.split('/').filter(Boolean).at(-1)
  const packageLabel =
    packageName?.client === client && packageName.cwd === cwd ? packageName.name?.name : null
  const showPackage = packageLabel && packageLabel !== cwd.split('/').filter(Boolean).at(-1)
  return (
    <>
      <svg
        width="13"
        height="13"
        viewBox="0 0 24 24"
        fill="none"
        stroke="currentColor"
        strokeWidth="2"
        strokeLinecap="round"
        strokeLinejoin="round"
        aria-hidden="true"
      >
        <path d="m8 9 3 3-3 3m5 0h3" />
        <path d="M3 6a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2v12a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z" />
      </svg>
      <span className={styles.title}>{title || 'Terminal'}</span>
      {showPackage && (
        <>
          <svg
            width="12"
            height="12"
            viewBox="0 0 24 24"
            fill="none"
            stroke="currentColor"
            strokeWidth="2"
            strokeLinecap="round"
            strokeLinejoin="round"
            aria-hidden="true"
          >
            <path d="M11 21.73a2 2 0 0 0 2 0l7-4A2 2 0 0 0 21 16V8a2 2 0 0 0-1-1.73l-7-4a2 2 0 0 0-2 0l-7 4A2 2 0 0 0 3 8v8a2 2 0 0 0 1 1.73z" />
            <path d="M12 22V12M3.3 7l7.703 4.734a2 2 0 0 0 1.994 0L20.7 7M7.5 4.27l9 5.15" />
          </svg>
          <span className={styles.worktree}>{packageLabel}</span>
        </>
      )}
      {showWorktree && (
        <>
          <svg
            width="12"
            height="12"
            viewBox="0 0 24 24"
            fill="none"
            stroke="currentColor"
            strokeWidth="2"
            strokeLinecap="round"
            strokeLinejoin="round"
            aria-hidden="true"
          >
            <path d="M6 3v12m12-6a9 9 0 0 1-9 9" />
            <circle cx="18" cy="6" r="3" />
            <circle cx="6" cy="18" r="3" />
          </svg>
          <span className={styles.worktree}>{worktree}</span>
        </>
      )}
      <svg
        width="13"
        height="13"
        viewBox="0 0 24 24"
        fill="none"
        stroke="currentColor"
        strokeWidth="2"
        strokeLinejoin="round"
        aria-hidden="true"
      >
        <path d="M20 20a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-8l-2-2H4a2 2 0 0 0-2 2v12a2 2 0 0 0 2 2z" />
      </svg>
      <span className={styles.location}>{location}</span>
      {actions}
      <Button type="button" aria-label="Expand terminal" onClick={expand}>
        <svg
          width="13"
          height="13"
          viewBox="0 0 24 24"
          fill="none"
          stroke="currentColor"
          strokeWidth="2"
          strokeLinecap="round"
          strokeLinejoin="round"
          aria-hidden="true"
        >
          <path d="M8 3H5a2 2 0 0 0-2 2v3m18 0V5a2 2 0 0 0-2-2h-3M3 16v3a2 2 0 0 0 2 2h3m8 0h3a2 2 0 0 0 2-2v-3" />
        </svg>
      </Button>
      <Button type="button" aria-label="Dismiss terminal" variants={{ armed }} onClick={dismiss}>
        {armed ? (
          'Esc'
        ) : (
          <svg
            width="13"
            height="13"
            viewBox="0 0 24 24"
            fill="none"
            stroke="currentColor"
            strokeWidth="2"
            strokeLinecap="round"
            aria-hidden="true"
          >
            <path d="m6 6 12 12M18 6 6 18" />
          </svg>
        )}
      </Button>
    </>
  )
}
