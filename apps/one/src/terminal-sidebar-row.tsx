import { ContextMenu, Input } from 'one/ui'
import type { WakuClient } from '@waku/client'
import { useState, useRef, useEffect } from 'react'
import { TerminalActivity } from './terminal-activity'
import { terminalSidebarAge } from './terminal-sidebar'
import {
  terminalCardLocation,
  terminalFallbackLocation,
  watchTerminalPackage,
  watchTerminalRepository,
  type TerminalRepository,
  type TerminalPackageInfo,
} from './terminal-card'
import styles from './desktop-home.style'
import rowStyles from './terminal-sidebar-row.style'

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
  client,
  cwd,
  projects,
  startedAt,
  now,
  id,
  drag,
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
  client: WakuClient | null
  cwd: string
  projects: readonly { path: string; name: string }[]
  startedAt?: number
  now: number
  id: string
  drag: {
    start(id: string, previousFocus: HTMLElement | null, release: () => void): boolean
    move(x: number, y: number): void
    end(x: number, y: number, cancel: boolean): void
    keyboard(id: string): void
  }
}) {
  const [edit, setEdit] = useState<string | null>(null)
  const [repository, setRepository] = useState<{
    client: WakuClient
    cwd: string
    value: TerminalRepository | null
  } | null>(null)
  const [pkg, setPkg] = useState<{
    client: WakuClient
    cwd: string
    value: TerminalPackageInfo | null
  } | null>(null)
  useEffect(() => {
    if (!client) return
    return watchTerminalRepository(client, cwd, (value) => setRepository({ client, cwd, value }))
  }, [client, cwd])
  useEffect(() => {
    if (!client) return
    return watchTerminalPackage(client, cwd, (value) => setPkg({ client, cwd, value }))
  }, [client, cwd])
  const repo = repository?.client === client && repository.cwd === cwd ? repository.value : null
  const packageInfo = pkg?.client === client && pkg.cwd === cwd ? pkg.value : null
  const packageName = packageInfo?.name
  const leaf = cwd.split('/').filter(Boolean).at(-1)
  const worktree = repo?.name && repo.name !== leaf ? repo.name : null
  const packageLabel = packageName && packageName !== leaf ? packageName : null
  const detail = repo?.root
    ? terminalCardLocation(cwd, projects, repo.root)
    : terminalFallbackLocation(cwd, packageInfo?.shell ?? null, packageInfo?.home ?? null)
  const age = terminalSidebarAge(startedAt, now)
  const done = useRef(false)
  const pointer = useRef<{
    id: number; x: number; y: number; dragging: boolean; previousFocus: HTMLElement | null
  } | null>(null)
  const suppressClick = useRef(false)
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
        <div
          role="button"
          tabIndex={0}
          aria-label={`${title}. Press Option Shift G to join the active terminal.`}
          data-terminal-row={id}
          className={`task-row ${rowStyles.row}`}
          aria-current={selected ? 'true' : undefined}
          onClick={() => {
            if (suppressClick.current) {
              suppressClick.current = false
              return
            }
            select()
          }}
          onPointerDown={(event) => {
            if (event.button !== 0 || pointer.current?.dragging || (event.target as Element).closest('button')) return
            pointer.current = {
              id: event.pointerId,
              x: event.clientX,
              y: event.clientY,
              dragging: false,
              previousFocus: document.activeElement as HTMLElement | null,
            }
          }}
          onPointerMove={(event) => {
            const current = pointer.current
            if (!current || current.id !== event.pointerId) return
            if (
              !current.dragging &&
              Math.hypot(event.clientX - current.x, event.clientY - current.y) >= 5
            ) {
              const row = event.currentTarget
              current.dragging = drag.start(id, current.previousFocus, () => {
                if (pointer.current !== current) return
                pointer.current = null
                suppressClick.current = false
                if (row.hasPointerCapture(current.id)) row.releasePointerCapture(current.id)
              })
              if (current.dragging) {
                suppressClick.current = true
                event.currentTarget.setPointerCapture(event.pointerId)
                event.currentTarget.focus()
              }
            }
            if (current.dragging) drag.move(event.clientX, event.clientY)
          }}
          onPointerUp={(event) => {
            const current = pointer.current
            if (current?.id !== event.pointerId) return
            pointer.current = null
            if (current.dragging) {
              drag.end(event.clientX, event.clientY, false)
              setTimeout(() => {
                suppressClick.current = false
              }, 0)
            }
          }}
          onPointerCancel={(event) => {
            const current = pointer.current
            if (current?.id !== event.pointerId) return
            pointer.current = null
            if (current.dragging)
              drag.end(event.clientX, event.clientY, true)
            suppressClick.current = false
          }}
          onLostPointerCapture={(event) => {
            const current = pointer.current
            if (current?.id !== event.pointerId) return
            pointer.current = null
            if (current.dragging) {
              drag.end(event.clientX, event.clientY, true)
              suppressClick.current = false
            }
          }}
          onKeyDown={(event) => {
            if (
              event.target !== event.currentTarget ||
              event.nativeEvent.isComposing ||
              event.repeat
            )
              return
            if (event.key === 'Escape' && pointer.current?.dragging) {
              const current = pointer.current
              pointer.current = null
              drag.end(0, 0, true)
              if (event.currentTarget.hasPointerCapture(current.id))
                event.currentTarget.releasePointerCapture(current.id)
              setTimeout(() => {
                suppressClick.current = false
              }, 0)
              event.preventDefault()
              event.stopPropagation()
              return
            }
            if (
              event.altKey &&
              event.shiftKey &&
              !event.metaKey &&
              !event.ctrlKey &&
              (event.code === 'KeyG' || event.key.toLowerCase() === 'g')
            ) {
              event.preventDefault()
              event.stopPropagation()
              drag.keyboard(id)
              return
            }
            if (event.key === 'Enter' || event.key === ' ') {
              event.preventDefault()
              select()
            }
          }}
        >
          <span className={rowStyles.top}>
            <span
              className={rowStyles.title}
              onDoubleClick={(event) => {
                event.stopPropagation()
                done.current = false
                setEdit(title)
              }}
            >
              {title}
            </span>
            <span className={rowStyles.activity} data-terminal-activity>
              <TerminalActivity running={running} lastExit={lastExit} unread={unread} />
            </span>
            <button
              type="button"
              data-terminal-control
              className={rowStyles.control}
              aria-label={pinned ? 'Unpin terminal' : 'Pin terminal'}
              onClick={(event) => {
                event.stopPropagation()
                pin()
              }}
            >
              <svg
                width="12"
                height="12"
                viewBox="0 0 24 24"
                stroke="currentColor"
                strokeWidth="2"
                fill={pinned ? 'currentColor' : 'none'}
                strokeLinecap="round"
                strokeLinejoin="round"
                aria-hidden="true"
              >
                <path d="M12 17v5M5 17h14v-2l-3-3V5l2-1V2H6v2l2 1v7l-3 3z" />
              </svg>
            </button>
            <button
              type="button"
              data-terminal-control
              className={rowStyles.control}
              aria-label={grouped ? 'Close terminal group' : 'Close terminal'}
              onClick={(event) => {
                event.stopPropagation()
                close()
              }}
            >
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
                <path d="M3 6h18M8 6V4h8v2m3 0-1 14H6L5 6m4 4v6m6-6v6" />
              </svg>
            </button>
          </span>
          <span className={rowStyles.detail}>
            <svg
              width="12"
              height="12"
              viewBox="0 0 24 24"
              fill="none"
              stroke="currentColor"
              strokeWidth="2"
              strokeLinejoin="round"
              aria-hidden="true"
            >
              {repo?.root ? (
                <path d="M20 20a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-8l-2-2H4a2 2 0 0 0-2 2v12a2 2 0 0 0 2 2z" />
              ) : (
                <>
                  <path d="m8 9 3 3-3 3m5 0h3" />
                  <rect x="3" y="4" width="18" height="16" rx="2" />
                </>
              )}
            </svg>
            <span className={rowStyles.location}>{detail}</span>
            {worktree && (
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
                <span className={rowStyles.chip}>{worktree}</span>
              </>
            )}
            {packageLabel && (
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
                <span className={rowStyles.chip}>{packageLabel}</span>
              </>
            )}
            {age && <span className={rowStyles.age}>{age}</span>}
          </span>
        </div>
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
