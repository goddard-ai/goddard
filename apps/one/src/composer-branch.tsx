import { DesktopLanguage, desktopText } from './desktop-language'
import { desktopShortcutProfile } from './desktop-shortcuts.macos'
import { workspaceKeys } from './workspace-keyboard'
import { BranchKeyboardPicker } from './branch-keyboard-picker'
import type { AgentSession, BranchMetadata, WakuClient } from '@waku/client'
import type { VirtualListHandle } from 'one'
import { AlertDialog, Input, Popover, Tooltip, VirtualList } from 'one/ui'
import { createButton } from 'onyxia/pandacss'
import { useCallback, useContext, useEffect, useMemo, useRef, useState } from 'react'
import {
  selectableBranches,
  nextBranchIndex,
  branchBusy,
  branchRows,
  branchSelection,
  type BranchChoice,
} from './branch-choice'
import { PickerIcon } from './picker-icon'
import { reviewRowAlignment } from './review-tree'
import type { WorkspacePickerTarget, WorkspacePreferences } from './workspace-picker'
import { subscribeWorkspaceInvalidation } from './workspace-invalidation'
import common from './composer-workspace.style'
import styles from './composer-branch.style'
import dialog from './archive-dialog.style'

const Row = createButton(() => common.row)
export function useCheckoutBranches(
  client: WakuClient,
  taskId: string,
  cwd: string,
  status: AgentSession['status'],
) {
  const [record, setRecord] = useState<{
    client: WakuClient
    cwd: string
    snapshot: BranchMetadata | null
  }>()
  const [version, setVersion] = useState(0)
  const refresh = useCallback(() => setVersion((v) => v + 1), [])
  useEffect(
    () => subscribeWorkspaceInvalidation(client, taskId, refresh, cwd),
    [client, taskId, refresh, cwd],
  )
  const busy = branchBusy(status)
  useEffect(() => {
    let active = true
    void client
      .request({
        type: 'workspace',
        operation: { type: 'inspectBranchMetadata', cwd, identity_only: false },
      })
      .then(
        (response) => {
          if (active && response.type === 'workspace' && response.result.type === 'branchMetadata')
            setRecord({ client, cwd, snapshot: response.result.snapshot })
        },
        () => {
          if (active) setRecord(undefined)
        },
      )
    return () => {
      active = false
    }
  }, [client, cwd, version, busy])
  return {
    refresh,
    snapshot: record?.client === client && record.cwd === cwd ? record.snapshot : undefined,
  }
}

export function ComposerBranch({
  task,
  target,
  preferences,
  snapshot,
  blocked,
  restoreFocus,
  onError,
  refresh,
}: {
  task: AgentSession
  target: WorkspacePickerTarget
  preferences: WorkspacePreferences
  snapshot: BranchMetadata
  blocked: boolean
  restoreFocus: () => void
  onError: (message: string) => void
  refresh: () => void
}) {
  const locale = useContext(DesktopLanguage)
  const chooseLabel = desktopText(locale, 'keyboard_options.choose_branch')
  const [hint, setHint] = useState<string>()
  useEffect(() => setHint(workspaceKeys(desktopShortcutProfile(), 'branch').hint), [])
  const [open, setOpen] = useState(false)
  const [query, setQuery] = useState('')
  const [creating, setCreating] = useState(false)
  const [name, setName] = useState('')
  const [highlight, setHighlight] = useState<number | null>(null)
  const [pending, setPending] = useState(false)
  const [reset, setReset] = useState<string | null>(null)
  const input = useRef<HTMLInputElement>(null)
  const list = useRef<VirtualListHandle>(null)
  const viewport = useRef({ y: 0, height: 0 })
  const unavailable = pending || target.disabled || branchBusy(task.status)
  const locked = blocked || unavailable
  const { selected, label, mode } = branchSelection(task, snapshot)
  const canCreate = mode === 'checkout'
  const rows = useMemo(
    () =>
      open ? branchRows(snapshot.branches, selected, query, Math.floor(Date.now() / 1000)) : [],
    [open, snapshot, selected, query],
  )
  const actions = useMemo(() => selectableBranches(rows, mode), [rows, mode])
  const count = actions.length + Number(canCreate)
  const highlighted = highlight == null || highlight >= count ? null : highlight
  useEffect(() => {
    if (locked || reset) {
      setOpen(false)
      if (locked || mode !== 'reset') setReset(null)
      return
    }
  }, [locked, reset, mode])
  useEffect(() => {
    if (open) refresh()
    else {
      setCreating(false)
      setName('')
      setQuery('')
      setHighlight(null)
    }
  }, [open, refresh])
  useEffect(() => {
    if (!open) return
    const frame = requestAnimationFrame(() => input.current?.focus())
    return () => cancelAnimationFrame(frame)
  }, [creating, open])
  function run(branch: string, operation: BranchChoice['mode']) {
    if (locked || !branch.trim()) return
    setOpen(false)
    setReset(null)
    setPending(true)
    void target
      .choose({ kind: 'branch', name: branch.trim(), mode: operation }, preferences)
      .catch((cause) =>
        onError(cause instanceof Error ? cause.message : 'Could not change branches.'),
      )
      .finally(() => {
        setPending(false)
        refresh()
      })
  }
  function pick(branch: string) {
    if (locked) return
    setOpen(false)
    if (mode === 'plan') {
      if (task.workspace?.kind === 'newWorktree' && task.workspace.baseBranch !== branch)
        run(branch, mode)
    } else if (branch !== snapshot.current) {
      if (mode === 'reset') {
        if (
          task.workspace?.kind === 'worktree' &&
          (snapshot.current || task.workspace.baseBranch !== branch)
        )
          setReset(branch)
      } else run(branch, mode)
    }
  }
  function move(delta: number) {
    const next = nextBranchIndex(highlighted, delta, count)
    if (next == null) return
    setHighlight(next)
    const row = actions[next]
    if (!row) return
    const index = rows.indexOf(row)
    const viewPosition = reviewRowAlignment(index, 26, viewport.current)
    if (viewPosition != null) list.current?.scrollToIndex({ index, animated: false, viewPosition })
  }
  function closeCreate() {
    setCreating(false)
    setName('')
    setHighlight(null)
  }
  const title = pending ? 'Switching…' : label
  return (
    <>
      {!unavailable && !open && !reset && (
        <BranchKeyboardPicker
          blocked={blocked}
          key={JSON.stringify([task.id, task.workspace, mode])}
          mode={mode}
          selected={selected}
          snapshot={snapshot}
          refresh={refresh}
          pick={pick}
          create={(name) => run(name, 'create')}
        />
      )}
      <Popover.Root
        open={open}
        onOpenChange={(value, details) => {
          if (!value && creating && details.reason === 'escape-key') {
            details.cancel()
            closeCreate()
            return
          }
          setOpen(value)
        }}
        onOpenChangeComplete={(visible) => {
          if (!visible && !blocked && !reset) restoreFocus()
        }}
      >
        <Tooltip.Root>
          <Tooltip.Trigger
            render={
              <Popover.Trigger
                className={common.chip}
                data-branch="true"
                disabled={locked}
                aria-label={chooseLabel + ': ' + title}
              />
            }
          >
            <PickerIcon icon="branch" />
            <span className={common.label}>{title}</span>
          </Tooltip.Trigger>
          <Tooltip.Popup className={common.tooltip}>
            {hint ? chooseLabel + ' (' + hint + ')' : chooseLabel}
          </Tooltip.Popup>
        </Tooltip.Root>
        {open && (
          <Popover.Popup
            className={styles.panel}
            side="top"
            align="start"
            sideOffset={6}
            aria-label="Branches"
          >
            {creating ? (
              <div className={styles.create}>
                <div className={styles.title}>
                  <PickerIcon icon="plus" size={14} />
                  Create and checkout new branch
                </div>
                <div className={styles.field}>
                  <Input
                    ref={input}
                    className={common.input}
                    value={name}
                    onValueChange={setName}
                    placeholder={desktopText(locale, 'input.new_branch_name')}
                    aria-label={desktopText(locale, 'input.new_branch_name')}
                    onKeyDown={(event) => {
                      if (event.isComposing) return
                      if (event.key === 'Escape') {
                        event.stopPropagation()
                        event.preventDefault()
                        closeCreate()
                      }
                      if (event.key === 'Enter') {
                        event.preventDefault()
                        if (!event.repeat) run(name, 'create')
                      }
                    }}
                  />
                </div>
                <div className={styles.hint}>{desktopText(locale, 'branches.create_hint')}</div>
              </div>
            ) : (
              <>
                <div className={common.header}>
                  <div className={common.field}>
                    <PickerIcon icon="search" size={15} />
                    <Input
                      ref={input}
                      className={common.input}
                      aria-label={desktopText(locale, 'input.search_branches')}
                      placeholder={desktopText(locale, 'input.search_branches')}
                      value={query}
                      onValueChange={(value) => {
                        setQuery(value)
                        setHighlight(value.trim() ? 0 : null)
                        list.current?.scrollToIndex({ index: 0, animated: false, viewPosition: 0 })
                      }}
                      onKeyDown={(event) => {
                        if (event.isComposing) return
                        if (event.key === 'Escape' && query) {
                          event.preventDefault()
                          event.stopPropagation()
                          setQuery('')
                          setHighlight(null)
                          list.current?.scrollToIndex({
                            index: 0,
                            animated: false,
                            viewPosition: 0,
                          })
                        }
                        if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
                          event.preventDefault()
                          move(event.key === 'ArrowDown' ? 1 : -1)
                        }
                        if (event.key === 'Enter') {
                          event.preventDefault()
                          if (event.repeat) return
                          const action = actions[highlighted ?? 0]
                          if (action) pick(action.name)
                          else if (canCreate) setCreating(true)
                        }
                      }}
                    />
                  </div>
                </div>
                <div className={styles.heading}>Branches</div>
                {rows.length ? (
                  <div
                    className={styles.list}
                    style={{ height: Math.min(260, rows.length * 26) + 'px' }}
                  >
                    <VirtualList
                      ref={list}
                      items={rows}
                      itemKey={(row) => row.name}
                      estimatedRowHeight={26}
                      style={{ flex: 1, minHeight: 0 }}
                      onViewportLayout={(size) => {
                        viewport.current.height = size.height
                      }}
                      onScroll={(event) => {
                        viewport.current.y = event.offset.y
                      }}
                      renderItem={(row) => {
                        const disabled = canCreate && row.checked_out_elsewhere
                        return (
                          <Row
                            type="button"
                            data-branch="true"
                            disabled={disabled}
                            aria-label={
                              disabled ? row.name + ' — Checked out in another worktree' : row.name
                            }
                            aria-pressed={row.name === selected}
                            data-active={highlighted != null && actions[highlighted] === row}
                            onClick={() => pick(row.name)}
                          >
                            <PickerIcon icon="branch" />
                            <span className={common.label}>{row.name}</span>
                            {row.name === selected && <PickerIcon icon="check" size={11} />}
                          </Row>
                        )
                      }}
                    />
                  </div>
                ) : (
                  <div className={styles.empty}>No branches found</div>
                )}
                {canCreate && (
                  <>
                    <div className={styles.divider} />
                    <div className={styles.list}>
                      <Row
                        type="button"
                        data-branch="true"
                        data-active={highlighted === actions.length}
                        onClick={() => setCreating(true)}
                      >
                        <PickerIcon icon="plus" />
                        Create and checkout new branch…
                      </Row>
                    </div>
                  </>
                )}
              </>
            )}
          </Popover.Popup>
        )}
      </Popover.Root>
      {reset && !locked && mode === 'reset' && (
        <AlertDialog.Root
          open
          onOpenChange={(visible) => {
            if (!visible) {
              setReset(null)
              restoreFocus()
            }
          }}
        >
          <AlertDialog.Viewport>
            <AlertDialog.Backdrop />
            <AlertDialog.Popup className={dialog.dialog}>
              <div className={dialog.header}>
                <AlertDialog.Title className={dialog.title}>
                  Change the worktree base to {reset}?
                </AlertDialog.Title>
                <AlertDialog.Description className={dialog.description}>
                  This discards uncommitted changes in the worktree.
                </AlertDialog.Description>
              </div>
              <div className={dialog.buttons}>
                <button
                  type="button"
                  autoFocus
                  className={dialog.row}
                  onClick={() => {
                    setReset(null)
                    restoreFocus()
                  }}
                >
                  Cancel
                </button>
                <button
                  type="button"
                  className={dialog.row}
                  onClick={() => {
                    run(reset, 'reset')
                    restoreFocus()
                  }}
                >
                  Change base
                </button>
              </div>
            </AlertDialog.Popup>
          </AlertDialog.Viewport>
        </AlertDialog.Root>
      )}
    </>
  )
}
