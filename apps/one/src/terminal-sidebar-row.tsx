import { ContextMenu, Input } from 'one/ui'
import { useState, useRef } from 'react'
import { TerminalActivity } from './terminal-activity'
import styles from './desktop-home.style'

export function TerminalSidebarRow({
  title,
  selected,
  pinned,
  running,
  lastExit,
  unread,
  select,
  rename,
  pin,
  close,
  grouped,
}: {
  title: string
  selected: boolean
  pinned: boolean
  running: boolean
  lastExit: number | null
  unread: boolean
  select: () => void
  rename: (title: string) => void
  pin: () => void
  close: () => void
  grouped: boolean
}) {
  const [edit, setEdit] = useState<string | null>(null)
  const done = useRef(false)
  function finish(cancel = false) {
    if (done.current) return
    done.current = true
    if (!cancel && edit?.trim()) rename(edit.trim())
    setEdit(null)
  }
  if (edit !== null)
    return (
      <div className="task-row">
        <Input
          autoFocus
          className={styles.renameInput}
          aria-label="Terminal title"
          value={edit}
          onValueChange={setEdit}
          onBlur={() => finish()}
          onKeyDown={(event) => {
            if (event.nativeEvent.isComposing || !['Enter', 'Escape'].includes(event.key)) return
            event.preventDefault()
            event.stopPropagation()
            finish(event.key === 'Escape')
          }}
        />
      </div>
    )
  return (
    <ContextMenu.Root>
      <ContextMenu.Trigger>
        <button
          type="button"
          className={`task-row ${styles.terminalRow}`}
          aria-current={selected ? 'true' : undefined}
          onClick={select}
        >
          {pinned && (
            <svg
              width="12"
              height="12"
              viewBox="0 0 24 24"
              stroke="currentColor"
              strokeWidth="2"
              fill="none"
              strokeLinecap="round"
              strokeLinejoin="round"
              aria-label="Pinned"
            >
              <path d="M12 17v5M5 17h14v-2l-3-3V5l2-1V2H6v2l2 1v7l-3 3z" />
            </svg>
          )}
          <span className={styles.terminalRowTitle}>{title}</span>
          <TerminalActivity running={running} lastExit={lastExit} unread={unread} />
        </button>
      </ContextMenu.Trigger>
      <ContextMenu.Popup className={styles.taskMenu}>
        <ContextMenu.Item
          className={styles.taskMenuItem}
          onClick={() => {
            done.current = false
            setEdit(title)
          }}
        >
          Rename
        </ContextMenu.Item>
        <ContextMenu.Item className={styles.taskMenuItem} onClick={pin}>
          {pinned ? 'Unpin' : 'Pin'}
        </ContextMenu.Item>
        <ContextMenu.Item className={styles.taskMenuItem} onClick={close}>
          {grouped ? 'Close terminal group' : 'Close terminal'}
        </ContextMenu.Item>
      </ContextMenu.Popup>
    </ContextMenu.Root>
  )
}
