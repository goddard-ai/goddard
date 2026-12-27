import type { AgentSession, BranchSnapshot, RepoWorktree, WakuClient } from '@waku/client'
import { Input, Popover, Tooltip } from 'one/ui'
import { createButton } from 'onyxia/pandacss'
import { useEffect, useRef, useState } from 'react'
import { canMoveTaskToWorktree } from './move-task-worktree'
import {
  existingWorktrees,
  listExistingWorktrees,
  workspaceBases,
  type WorkspacePreferences,
  type WorkspacePickerTarget,
  type WorkspaceChoice,
} from './workspace-picker'
import styles from './composer-workspace.style'

const Row = createButton(() => styles.row)
const Back = createButton(() => styles.back)
function Icon({
  icon,
  size = 12,
}: {
  icon: 'local' | 'fork' | 'check' | 'next' | 'back' | 'search'
  size?: number
}) {
  if (icon === 'local')
    return (
      <svg
        width={size}
        height={size}
        viewBox="0 0 12 12"
        fill="none"
        stroke="currentColor"
        strokeLinejoin="round"
        aria-hidden="true"
      >
        <g transform="translate(0.998 2)">
          <path d="M0,6.9091 C0,6.87745 0,6.8616 0.000955,6.84825 C0.01426,6.66225 0.162235,6.51425 0.34825,6.50095 C0.36161,6.5 0.377435,6.5 0.409095,6.5 L9.590905,6.5 C9.622555,6.5 9.638405,6.5 9.651755,6.50095 C9.837755,6.51425 9.985755,6.66225 9.999055,6.84825 C10,6.8616 10,6.87745 10,6.9091 C10,6.9935 10,7.2357 9.997455,7.27135 C9.961955,7.7674 9.567405,8.16195 9.071355,8.19745 C9.035705,8.2 8.993505,8.2 8.909105,8.2 L1.09091,8.2 C1.006495,8.2 0.964285,8.2 0.928665,8.19745 C0.43262,8.16195 0.038025,7.7674 0.00255,7.27135 C0,7.2357 0,6.9935 0,6.9091 Z" />
          <path d="M0.75,6.5 L0.75,2.8 C0.75,1.385785 0.75,0.67868 1.18934,0.23934 C1.62868,-0.2 2.33579,-0.2 3.75,-0.2 L6.25,-0.2 C7.664205,-0.2 8.371305,-0.2 8.810655,0.23934 C9.25,0.67868 9.25,1.385785 9.25,2.8 L9.25,6.5" />
        </g>
      </svg>
    )
  return (
    <svg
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
      {icon === 'search' && <circle cx="11" cy="11" r="8" />}
      <path
        d={
          {
            fork: 'M2 12h9L21 2 M13 2h8v8 M13 14l8 8 M13 22h8v-8',
            check: 'M20 6 9 17l-5-5',
            next: 'm9 6 6 6-6 6',
            back: 'm15 18-6-6 6-6',
            search: 'm21 21-4.35-4.35',
          }[icon]
        }
      />
    </svg>
  )
}
type Item = { label: string; action: WorkspaceChoice | 'current' | 'browse'; selected?: boolean }
export function ComposerWorkspace({
  client,
  task,
  target,
  preferences,
  blocked,
  restoreFocus,
  onError,
}: {
  client: WakuClient
  task: AgentSession
  target: WorkspacePickerTarget
  preferences: WorkspacePreferences
  blocked: boolean
  restoreFocus: () => void
  onError: (message: string) => void
}) {
  const { path, draft, disabled } = target
  const [open, setOpen] = useState(false)
  const [browse, setBrowse] = useState(false)
  const [name, setName] = useState('')
  const [query, setQuery] = useState('')
  const [highlight, setHighlight] = useState<number | null>(null)
  const [snapshot, setSnapshot] = useState<BranchSnapshot | null | undefined>()
  const [entries, setEntries] = useState<RepoWorktree[] | null>(null)
  const [failed, setFailed] = useState(false)
  const [pending, setPending] = useState<WorkspaceChoice['kind'] | null>(null)
  const input = useRef<HTMLInputElement | null>(null)
  const rows = useRef<Array<HTMLButtonElement | null>>([])
  const workspace = task.workspace
  const bound = workspace?.kind === 'worktree'
  const local = !workspace || workspace.kind === 'local'
  const movable = canMoveTaskToWorktree(task)
  const [gitless, setGitless] = useState(false)
  const hidden = gitless && !bound && !open
  useEffect(() => {
    if (open || bound) return
    let active = true
    void client
      .request({
        type: 'workspace',
        operation: { type: 'inspectBranchMetadata', cwd: path, identity_only: true },
      })
      .then(
        (response) => {
          if (active && response.type === 'workspace' && response.result.type === 'branchMetadata')
            setGitless(response.result.snapshot == null)
        },
        () => {},
      )
    return () => {
      active = false
    }
  }, [client, path, bound, open])
  const locked = blocked || disabled || !!pending || (!draft && !movable)
  useEffect(() => {
    if (locked || hidden) {
      setOpen(false)
      return
    }
    const toggle = (raw: Event) => {
      const event = raw as KeyboardEvent
      if (
        event.defaultPrevented ||
        event.isComposing ||
        event.repeat ||
        !event.metaKey ||
        !event.altKey ||
        event.ctrlKey ||
        event.shiftKey ||
        event.code !== 'KeyN'
      )
        return
      event.preventDefault()
      setOpen((value) => !value)
    }
    document.addEventListener('keydown', toggle)
    return () => document.removeEventListener('keydown', toggle)
  }, [locked, hidden])
  useEffect(() => {
    if (!open) {
      setEntries(null)
      setName('')
      setBrowse(false)
      setQuery('')
      setHighlight(null)
      return
    }
    let active = true
    void client
      .request({ type: 'workspace', operation: { type: 'inspectBranches', cwd: path } })
      .then(
        (response) => {
          if (active && response.type === 'workspace' && response.result.type === 'branches') {
            setSnapshot(response.result.snapshot)
            setGitless(response.result.snapshot == null)
          }
        },
        () => {
          if (active) setSnapshot(undefined)
        },
      )
    return () => {
      active = false
    }
  }, [open, client, path])
  useEffect(() => {
    if (!open) return
    input.current?.focus()
    if (!browse) return
    let active = true
    setEntries(null)
    setFailed(false)
    void listExistingWorktrees(client, path).then(
      (result) => {
        if (active) setEntries(result)
      },
      () => {
        if (active) setFailed(true)
      },
    )
    return () => {
      active = false
    }
  }, [browse, open, client, path])
  const existing = browse ? existingWorktrees(entries ?? [], path, query) : []
  useEffect(() => {
    if (browse) setHighlight(query.trim() && existing.length ? 1 : null)
  }, [browse, query, existing.length])
  if (hidden) return null
  const work: Item[] = []
  if (bound && !browse) work.push({ label: workspace.name, action: 'current', selected: true })
  work.push({ label: 'Local', action: { kind: 'local' }, selected: local })
  if (draft && snapshot !== null && !browse)
    work.push({ label: 'Existing worktree', action: 'browse' })
  const more: Item[] = []
  const requested = name.trim() || null
  if (browse) {
    for (const entry of existing)
      more.push({
        label: entry.name,
        action: entry,
        selected: bound && workspace.path === entry.path,
      })
  } else if (snapshot !== null) {
    if (movable) more.push({ label: 'Move to worktree', action: { kind: 'move', name: requested } })
    if (draft)
      for (const base of workspaceBases(workspace, snapshot ?? null))
        more.push({
          label: base ? 'From ' + base : 'From default branch',
          action: { kind: 'create', base, name: requested },
        })
  }
  const items = [...work, ...more]
  function choose(item: Item) {
    if (locked) return
    const choice = item.action
    if (choice === 'browse') {
      setEntries(null)
      setBrowse(true)
      setHighlight(null)
      return
    }
    setOpen(false)
    if (choice === 'current' || item.selected || (!draft && choice.kind !== 'move')) return
    setPending(choice.kind)
    void target
      .choose(choice, preferences)
      .catch((error) =>
        onError(error instanceof Error ? error.message : 'Could not change workspace.'),
      )
      .finally(() => setPending(null))
  }
  function row(item: Item, index: number) {
    const entry =
      typeof item.action !== 'string' && item.action.kind === 'existing' ? item.action : null
    return (
      <Row
        key={entry?.path ?? index}
        type="button"
        ref={(node) => {
          rows.current[index] = node
        }}
        data-active={highlight === index}
        data-entry={!!entry}
        aria-pressed={item.selected}
        onClick={() => choose(item)}
      >
        <Icon
          icon={typeof item.action !== 'string' && item.action.kind === 'local' ? 'local' : 'fork'}
        />
        <span className={styles.label}>
          {item.label}
          {entry && <span className={styles.detail}>{entry.path}</span>}
        </span>
        {item.selected && <Icon icon="check" size={11} />}
        {item.action === 'browse' && <Icon icon="next" />}
      </Row>
    )
  }
  const label =
    pending === 'create'
      ? 'Creating…'
      : pending === 'move'
        ? 'Moving…'
        : bound
          ? workspace.name
          : local
            ? 'Local'
            : 'New worktree'
  const message = failed
    ? 'Could not load worktrees. Go back and try again.'
    : !entries
      ? 'Loading worktrees…'
      : query.trim()
        ? 'No matching worktrees.'
        : 'No existing worktrees.'
  return (
    <Popover.Root
      open={open}
      onOpenChange={setOpen}
      onOpenChangeComplete={(visible) => {
        if (visible) input.current?.focus()
        else if (!blocked) restoreFocus()
      }}
    >
      <Tooltip.Root>
        <Tooltip.Trigger
          render={
            <Popover.Trigger
              disabled={locked}
              data-accent={local && preferences.accent}
              className={styles.chip}
              aria-label={'Workspace: ' + label}
            />
          }
        >
          <Icon icon={local ? 'local' : 'fork'} />
          <span className={styles.label}>{label}</span>
        </Tooltip.Trigger>
        <Tooltip.Popup className={styles.tooltip}>Toggle Workspace (⌥⌘N)</Tooltip.Popup>
      </Tooltip.Root>
      <Popover.Popup
        className={styles.panel}
        side="top"
        align="start"
        sideOffset={6}
        aria-label="Workspace"
      >
        <div className={styles.header}>
          {browse && (
            <Back
              type="button"
              aria-label="Back to options"
              onClick={() => {
                setQuery('')
                setBrowse(false)
                setHighlight(null)
              }}
            >
              <Icon icon="back" />
            </Back>
          )}
          <div className={styles.field}>
            <Icon icon={browse ? 'search' : 'fork'} size={15} />
            <Input
              ref={input}
              className={styles.input}
              aria-label={browse ? 'Find a worktree' : 'Worktree name'}
              placeholder={browse ? 'Find a worktree…' : 'Worktree name'}
              value={browse ? query : name}
              onValueChange={browse ? setQuery : setName}
              onKeyDown={(event) => {
                if (event.isComposing) return
                if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
                  event.preventDefault()
                  const step = event.key === 'ArrowDown' ? 1 : -1
                  const next =
                    ((highlight ?? (step > 0 ? -1 : 0)) + step + items.length) % items.length
                  setHighlight(next)
                  rows.current[next]?.scrollIntoView({ block: 'nearest' })
                } else if (event.key === 'Enter') {
                  event.preventDefault()
                  if (!event.repeat) choose(items[highlight ?? 0] ?? items[0]!)
                } else if (event.key === 'Escape' && (browse ? query : name)) {
                  event.preventDefault()
                  event.stopPropagation()
                  if (browse) setQuery('')
                  else setName('')
                }
              }}
            />
          </div>
        </div>
        {!browse && <div className={styles.heading}>Work in</div>}
        <div className={styles.list}>{work.map(row)}</div>
        {browse && <div className={styles.divider} />}
        {browse && !more.length && (
          <div className={styles.message} role="status">
            {message}
          </div>
        )}
        {!browse && more.length > 0 && <div className={styles.heading}>New worktree</div>}
        <div className={styles.list}>
          {more.map((item, index) => row(item, work.length + index))}
        </div>
      </Popover.Popup>
    </Popover.Root>
  )
}
