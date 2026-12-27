import { WorkspaceKeyboardPicker } from './workspace-keyboard-picker'
import { workspaceKeys } from './workspace-keyboard'
import { desktopShortcutProfile } from './desktop-shortcuts.macos'
import { branchBusy, inspectBranches } from './branch-choice'
import { PickerIcon as Icon } from './picker-icon'
import { ComposerBranch, useCheckoutBranches } from './composer-branch'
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
  const cwd = bound ? workspace.path : path
  const branches = useCheckoutBranches(client, task.id, cwd, task.status)
  const hidden = branches.snapshot === null && !bound && !open
  const locked = blocked || disabled || !!pending || (!draft && !movable)
  const [hint, setHint] = useState<string>()
  useEffect(() => setHint(workspaceKeys(desktopShortcutProfile()).hint), [])
  useEffect(() => {
    if (locked || hidden) setOpen(false)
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
    void inspectBranches(client, path).then(
      (result) => {
        if (active) setSnapshot(result)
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
    const frame = requestAnimationFrame(() => input.current?.focus())
    return () => cancelAnimationFrame(frame)
  }, [open, browse])
  useEffect(() => {
    if (!open || !browse) return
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
  const keyboard =
    draft && !disabled && !pending && !branchBusy(task.status) ? (
      <WorkspaceKeyboardPicker
        key={JSON.stringify([task.project_id, task.workspace])}
        workspace={workspace}
        git={branches.snapshot !== null}
        blocked={blocked || open}
        choose={(kind) => applyChoice({ kind })}
      />
    ) : null
  if (hidden) return keyboard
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
    applyChoice(choice)
  }
  function applyChoice(choice: WorkspaceChoice) {
    if (locked) return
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
    <>
      {keyboard}
      <Popover.Root
        open={open}
        onOpenChange={setOpen}
        onOpenChangeComplete={(visible) => {
          if (!visible && !blocked) restoreFocus()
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
          <Tooltip.Popup className={styles.tooltip}>
            Toggle Workspace{hint && ' (' + hint + ')'}
          </Tooltip.Popup>
        </Tooltip.Root>
        {open && (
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
        )}
      </Popover.Root>
      {branches.snapshot && (
        <ComposerBranch
          key={cwd}
          task={task}
          target={target}
          preferences={preferences}
          snapshot={branches.snapshot}
          refresh={branches.refresh}
          blocked={blocked || !!pending}
          onError={onError}
          restoreFocus={restoreFocus}
        />
      )}
    </>
  )
}
