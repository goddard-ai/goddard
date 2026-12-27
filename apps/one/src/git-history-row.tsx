import type { CommitEntry } from '@waku/client'
import { One } from 'one'
import { ContextMenu, Tooltip } from 'one/ui'
import { createButton } from 'onyxia/pandacss'
import { useContext, useEffect, useLayoutEffect, useRef, useState } from 'react'
import { createPortal } from 'react-dom'
import { commitCardPlacement } from './git-preview-layout'
import { DesktopLanguage, desktopText } from './desktop-language'
import { sidebarAge } from './sidebar-age'
import { commitBody, commitClipboardMessage } from './git-commit-text'
import { commitAuthorAvatar } from './commit-author-avatar'
import styles from './git-history-row.style'
import gitStyles from './git-panel.style'

export type CommitLane = 'head' | 'worktree' | 'baseHead' | 'firstBase' | 'base'

const Row = createButton(() => styles.row)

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

function commitAnchor(element: HTMLElement) {
  const bounds = element.getBoundingClientRect()
  const width = element.closest('aside')?.getBoundingClientRect().width ?? bounds.width
  const viewport = { width: window.innerWidth, height: window.innerHeight }
  return { bounds, width, viewport }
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
  const locale = useContext(DesktopLanguage)
  const age = sidebarAge(commit.authored_at * 1000, Date.now(), locale)
  const [hovered, setHovered] = useState(false)
  const [anchor, setAnchor] = useState<ReturnType<typeof commitAnchor> | null>(null)
  const menuOpen = useRef(false)
  const row = useRef<HTMLButtonElement>(null)
  const [copyError, setCopyError] = useState(false)
  useEffect(() => {
    if (highlighted) row.current?.scrollIntoView({ block: 'nearest' })
  }, [highlighted])
  function dismiss() {
    setHovered(false)
    setAnchor(null)
  }
  useEffect(() => {
    if (!hovered) return
    const timer = setTimeout(() => {
      if (!menuOpen.current && row.current) setAnchor(commitAnchor(row.current))
    }, 350)
    window.addEventListener('scroll', dismiss, true)
    window.addEventListener('resize', dismiss)
    window.addEventListener('keydown', dismiss, true)
    return () => {
      clearTimeout(timer)
      window.removeEventListener('scroll', dismiss, true)
      window.removeEventListener('resize', dismiss)
      window.removeEventListener('keydown', dismiss, true)
    }
  }, [hovered, commit.sha])
  function openDiff(element: HTMLElement) {
    dismiss()
    onOpen(element)
  }
  async function copy(text: string) {
    setCopyError(false)
    try {
      if (!(await One.Clipboard.setString(text))) setCopyError(true)
    } catch {
      setCopyError(true)
    }
  }
  return (
    <ContextMenu.Root
      onOpenChange={(visible) => {
        menuOpen.current = visible
        if (visible) dismiss()
      }}
    >
      <ContextMenu.Trigger>
        <Row
          type="button"
          ref={row}
          aria-current={selected ? 'true' : undefined}
          onPointerEnter={(event) => {
            if (event.pointerType === 'mouse' && !menuOpen.current) setHovered(true)
          }}
          onPointerLeave={dismiss}
          onPointerDown={dismiss}
          onClick={(event) => openDiff(event.currentTarget)}
        >
          {lane && <Graph lane={lane} />}
          <span className={styles.subject}>{commit.subject}</span>
          {unpushed && (
            <Tooltip.Root>
              <Tooltip.Trigger render={<span />} className={styles.unpushed}>
                <svg
                  width="10"
                  height="10"
                  viewBox="0 0 24 24"
                  fill="none"
                  stroke="currentColor"
                  strokeWidth="2"
                  strokeLinecap="round"
                  strokeLinejoin="round"
                  aria-label={desktopText(locale, 'git_panel.unpushed')}
                >
                  <path d="M12 19V5M5 12l7-7 7 7" />
                </svg>
              </Tooltip.Trigger>
              <Tooltip.Popup className={styles.tip}>
                {desktopText(locale, 'git_panel.unpushed')}
              </Tooltip.Popup>
            </Tooltip.Root>
          )}
          <span className={styles.age}>{age}</span>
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
      {hovered &&
        anchor &&
        document.body &&
        createPortal(<CommitCard commit={commit} age={age} anchor={anchor} />, document.body)}
      <ContextMenu.Popup className={gitStyles.fileMenu}>
        <ContextMenu.Item className={gitStyles.fileMenuItem} onClick={() => void copy(commit.sha)}>
          {desktopText(locale, 'git_panel.copy_commit_hash')}
        </ContextMenu.Item>
        <ContextMenu.Item
          className={gitStyles.fileMenuItem}
          onClick={() => void copy(commitClipboardMessage(commit))}
        >
          {desktopText(locale, 'git_panel.copy_commit_message')}
        </ContextMenu.Item>
        <ContextMenu.Item
          className={gitStyles.fileMenuItem}
          onClick={() => {
            if (row.current) openDiff(row.current)
          }}
        >
          {desktopText(locale, 'git_panel.open_commit_diff')}
        </ContextMenu.Item>
      </ContextMenu.Popup>
      {copyError && <p role="alert">Could not copy to clipboard.</p>}
    </ContextMenu.Root>
  )
}

function CommitCard({
  commit,
  age,
  anchor,
}: {
  commit: CommitEntry
  age: string | null
  anchor: ReturnType<typeof commitAnchor>
}) {
  const card = useRef<HTMLDivElement>(null)
  const [height, setHeight] = useState(0)
  const position = commitCardPlacement(anchor.bounds, anchor.width, anchor.viewport, height)
  useLayoutEffect(() => {
    const node = card.current
    if (!node) return
    const measure = () => setHeight(node.getBoundingClientRect().height)
    measure()
    const observer = new ResizeObserver(measure)
    observer.observe(node)
    return () => observer.disconnect()
  }, [])
  const body = commitBody(commit.body)
  const avatar = commitAuthorAvatar(commit.author_email)
  return (
    <div
      ref={card}
      role="tooltip"
      style={{ ...position, opacity: height ? 1 : 0 }}
      className={styles.card}
      onPointerDown={(event) => event.stopPropagation()}
      onClick={(event) => event.stopPropagation()}
    >
      <div className={styles.cardSubject}>{commit.subject}</div>
      {body && <div className={styles.cardBody}>{body}</div>}
      <div className={styles.cardMeta}>
        {avatar && <img className={styles.cardAvatar} src={avatar} alt="" />}
        <span className={styles.cardByline}>
          {commit.author ? `${commit.author} · ` : ''}
          {age}
        </span>
        {commit.additions + commit.deletions > 0 && (
          <>
            <span className={styles.additions}>+{commit.additions}</span>
            <span className={styles.deletions}>-{commit.deletions}</span>
          </>
        )}
      </div>
    </div>
  )
}
