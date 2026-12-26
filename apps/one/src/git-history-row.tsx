import type { CommitEntry } from '@waku/client'
import { One } from 'one'
import { ContextMenu } from 'one/ui'
import { createButton } from 'onyxia/pandacss'
import { useEffect, useLayoutEffect, useRef, useState } from 'react'
import { commitAuthorAvatar } from './commit-author-avatar'
import styles from './git-history-row.style'
import gitStyles from './git-panel.style'

export type CommitLane = 'head' | 'worktree' | 'baseHead' | 'firstBase' | 'base'

const Row = createButton(() => styles.row)

function age(authoredAt: number): string {
  const seconds = Math.max(0, Math.floor(Date.now() / 1000 - authoredAt))
  if (seconds < 60) return 'just now'
  if (seconds < 3600) return `${Math.floor(seconds / 60)}m`
  if (seconds < 86400) return `${Math.floor(seconds / 3600)}h`
  return `${Math.floor(seconds / 86400)}d`
}

function Graph({ lane }: { lane: CommitLane }) {
  const base = lane === 'baseHead' || lane === 'firstBase' || lane === 'base'
  const x = base ? 13.5 : 5.5
  return (
    <svg className={styles.graph} width="18" height="26" viewBox="0 0 18 26" aria-hidden="true">
      {lane === 'firstBase' ? (
        <path className={styles.line} d="M5.5 0 C5.5 6.5 13.5 6.5 13.5 13 M13.5 13 V26" />
      ) : (
        <path
          className={styles.line}
          d={`M${x} ${lane === 'head' || lane === 'baseHead' ? 13 : 0} V26`}
        />
      )}
      <circle className={base ? styles.baseDot : styles.worktreeDot} cx={x} cy="13" r="3" />
    </svg>
  )
}

export function GitHistoryRow({
  commit,
  lane,
  unpushed,
  selected,
  highlighted,
  onOpen,
}: {
  commit: CommitEntry
  lane?: CommitLane
  unpushed?: boolean
  selected?: boolean
  highlighted?: boolean
  onOpen: (row: HTMLElement) => void
}) {
  const [open, setOpen] = useState(false)
  const [above, setAbove] = useState(false)
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null)
  const wrapper = useRef<HTMLDivElement>(null)
  const row = useRef<HTMLButtonElement>(null)
  const card = useRef<HTMLDivElement>(null)
  const [copyError, setCopyError] = useState(false)
  useEffect(() => {
    if (highlighted) wrapper.current?.scrollIntoView({ block: 'nearest' })
  }, [highlighted])
  useEffect(
    () => () => {
      if (timer.current) clearTimeout(timer.current)
    },
    [],
  )
  useEffect(() => {
    if (!open) return
    const close = () => setOpen(false)
    window.addEventListener('scroll', close, true)
    window.addEventListener('resize', close)
    return () => {
      window.removeEventListener('scroll', close, true)
      window.removeEventListener('resize', close)
    }
  }, [open])
  useLayoutEffect(() => {
    if (!open || !wrapper.current || !card.current) return
    const bounds = wrapper.current.getBoundingClientRect()
    const panel = wrapper.current.closest('aside')?.getBoundingClientRect()
    const bottom = panel?.bottom ?? window.innerHeight
    setAbove(bounds.bottom + 4 + card.current.getBoundingClientRect().height > bottom - 8)
  }, [open])
  const body = commit.body
    .split('\n\n')
    .map((paragraph) => paragraph.split('\n').join(' '))
    .join('\n\n')
  const avatar = open ? commitAuthorAvatar(commit.author_email) : null
  function openDiff(element: HTMLElement) {
    if (timer.current) clearTimeout(timer.current)
    timer.current = null
    setOpen(false)
    onOpen(element)
  }
  async function copy(text: string) {
    setCopyError(false)
    try {
      if (!await One.Clipboard.setString(text)) setCopyError(true)
    } catch {
      setCopyError(true)
    }
  }
  return (
    <div
      className={styles.wrapper}
      data-open={open ? 'true' : undefined}
      ref={wrapper}
      onPointerEnter={(event) => {
        if (event.pointerType !== 'mouse') return
        if (timer.current) clearTimeout(timer.current)
        timer.current = setTimeout(() => {
          timer.current = null
          setOpen(true)
        }, 350)
      }}
      onPointerLeave={() => {
        if (timer.current) clearTimeout(timer.current)
        timer.current = null
        setOpen(false)
      }}
    >
      <ContextMenu.Root>
        <ContextMenu.Trigger>
          <Row
            ref={row}
            type="button"
            aria-current={selected ? 'true' : undefined}
            onClick={(event) => openDiff(event.currentTarget)}
          >
            {lane && <Graph lane={lane} />}
            <span className={styles.subject}>{commit.subject}</span>
            {unpushed && (
              <svg
                className={styles.unpushed}
                width="10"
                height="10"
                viewBox="0 0 24 24"
                fill="none"
                stroke="currentColor"
                strokeWidth="2"
                strokeLinecap="round"
                strokeLinejoin="round"
                aria-label="Unpushed commit"
              >
                <path d="M12 19V5M5 12l7-7 7 7" />
              </svg>
            )}
            <span className={styles.age}>{age(commit.authored_at)}</span>
            {highlighted && (
              <svg
                width="10"
                height="10"
                viewBox="0 0 24 24"
                fill="none"
                stroke="currentColor"
                strokeWidth="2"
                strokeLinecap="round"
                strokeLinejoin="round"
                aria-hidden="true"
              >
                <path d="m9 6 6 6-6 6" />
              </svg>
            )}
          </Row>
        </ContextMenu.Trigger>
        <ContextMenu.Popup className={gitStyles.fileMenu}>
          <ContextMenu.Item className={gitStyles.fileMenuItem}
            onClick={() => void copy(commit.sha)}>
            Copy commit hash
          </ContextMenu.Item>
          <ContextMenu.Item className={gitStyles.fileMenuItem}
            onClick={() => void copy(commit.body.trim()
              ? `${commit.subject}\n\n${commit.body.trim()}`
              : commit.subject)}>
            Copy commit message
          </ContextMenu.Item>
          <ContextMenu.Item className={gitStyles.fileMenuItem}
            onClick={() => { if (row.current) openDiff(row.current) }}>
            Open commit diff
          </ContextMenu.Item>
        </ContextMenu.Popup>
      </ContextMenu.Root>
      {copyError && <p role="alert">Could not copy to clipboard.</p>}
      {open && (
        <div
          ref={card}
          className={styles.card}
          data-above={above ? 'true' : undefined}
          onPointerDown={(event) => event.stopPropagation()}
          onClick={(event) => event.stopPropagation()}
        >
          <div className={styles.cardSubject}>{commit.subject}</div>
          {body && <div className={styles.cardBody}>{body}</div>}
          <div className={styles.cardMeta}>
            {avatar && <img className={styles.cardAvatar} src={avatar} alt="" />}
            <span className={styles.cardByline}>
              {commit.author ? `${commit.author} · ` : ''}
              {age(commit.authored_at)}
            </span>
            {commit.additions + commit.deletions > 0 && (
              <>
                <span className={styles.additions}>+{commit.additions}</span>
                <span className={styles.deletions}>-{commit.deletions}</span>
              </>
            )}
          </div>
        </div>
      )}
    </div>
  )
}
