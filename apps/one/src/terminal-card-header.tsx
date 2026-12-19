import { createButton } from 'onyxia/pandacss'
import type { WakuClient } from '@waku/client'
import { useEffect, useState } from 'react'
import { terminalCardLocation, watchTerminalRepository } from './terminal-card'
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
    root: string | null
  } | null>(null)
  useEffect(
    () => watchTerminalRepository(client, cwd, (root) => setRepository({ client, cwd, root })),
    [client, cwd],
  )
  const location = terminalCardLocation(
    cwd,
    projects,
    repository?.client === client && repository.cwd === cwd ? repository.root : null,
  )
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
