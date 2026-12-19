import { useState, useRef, useEffect, type RefObject } from 'react'
import menu from './desktop-home.style'
import pane from './terminal-pane-menu.style'
import { AlertDialog, Menu, Input, TextArea } from 'one/ui'
import { createButton } from 'onyxia/pandacss'
import { useSnapshot } from 'onyxia/valtio'
import { draftCommands, registerSaveComposer } from './palette-save'
import {
  changeSaved,
  undoSavedDraft,
  forgetSavedDraft,
  filterSaved,
  type DraftChange,
  populated,
  readSaved,
  parkDraft,
  useDraft,
  type SavedDraft,
} from './saved-drafts'
import styles from './saved-draft-control.style'

const Badge = createButton(() => styles.badge)
const Row = createButton(() => styles.row)

export function SavedDraftControl({
  store,
  target,
  storageKey,
  input,
  blocked,
  report,
}: {
  store: Parameters<typeof parkDraft>[2]
  target: Parameters<typeof parkDraft>[3]
  storageKey: string
  input: RefObject<HTMLElement | null>
  blocked: boolean
  report: (error: string | null) => void
}) {
  const state = useSnapshot(store)
  const [rows, setRows] = useState<SavedDraft[]>([])
  const [open, setOpen] = useState(false)
  const [hidden, setHidden] = useState(false)
  const [query, setQuery] = useState('')
  const [editing, setEditing] = useState<SavedDraft | null>(null)
  const [text, setText] = useState('')
  const [error, setError] = useState('')
  function show() {
    reload()
    setEditing(null)
    setQuery('')
    setHidden(false)
    setError('')
    setOpen(true)
  }
  function apply(row: SavedDraft, change: DraftChange) {
    try {
      setRows(changeSaved(localStorage, storageKey, row, change))
      if (change.type === 'delete') forgetSavedDraft(store, storageKey, row.id)
      setEditing(null)
      setError('')
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : 'Could not update draft.')
    }
  }
  const mounted = useRef(false)
  useEffect(() => {
    mounted.current = true
    return () => {
      mounted.current = false
    }
  }, [])
  function reload() {
    try {
      setRows(readSaved(localStorage, storageKey))
    } catch {
      report('Could not read saved drafts.')
    }
  }
  useEffect(() => {
    if (!target.incognito) reload()
  }, [storageKey, target.incognito])
  useEffect(
    () =>
      registerSaveComposer({
        viewDrafts: target.incognito ? undefined : show,
        focused: () => !!input.current && document.activeElement === input.current,
        saveIfPopulated: () => {
          if (!populated(store.drafts[target.id]?.draft)) return false
          if (blocked) {
            report('This draft is busy.')
            return true
          }
          try {
            const saving = parkDraft(localStorage, storageKey, store, target)
            reload()
            void saving?.catch(() => {
              if (mounted.current) report('Draft saved locally. Could not clear the synced copy.')
            })
          } catch {
            report('Could not save draft.')
          }
          return true
        },
      }),
    [store, storageKey, target.id, target.incognito, blocked],
  )
  useEffect(() => {
    if (blocked || open || target.incognito) return
    function undo(raw: Event) {
      const event = raw as KeyboardEvent
      if (
        event.defaultPrevented ||
        event.repeat ||
        event.isComposing ||
        !event.metaKey ||
        event.ctrlKey ||
        event.shiftKey ||
        event.altKey ||
        event.key.toLowerCase() !== 'z'
      )
        return
      const active = document.activeElement
      const inField = !!input.current && active === input.current
      if (
        !inField &&
        (!draftCommands() || (active && active !== document.body && active.tagName !== 'BUTTON'))
      )
        return
      if (
        document.querySelector(
          '[role="dialog"], [role="alertdialog"], [role="menu"], [role="listbox"]',
        )
      )
        return
      try {
        const action = undoSavedDraft(localStorage, storageKey, store, target, inField)
        if (!action) return
        event.preventDefault()
        event.stopPropagation()
        if (action.kind === 'use') show()
        else input.current?.focus()
        void action.done
          .then((confirmed) => {
            if (!mounted.current) return
            reload()
            if (!confirmed)
              report(
                'Kept the saved copy because draft sync is unavailable or the message changed.',
              )
          })
          .catch(() => {
            if (mounted.current) report('Could not sync draft undo. Check the saved copy.')
          })
      } catch {
        report('Could not undo the saved draft change.')
      }
    }
    document.addEventListener('keydown', undo)
    return () => document.removeEventListener('keydown', undo)
  }, [blocked, open, store, storageKey, target.id, target.incognito])
  async function restore(row: SavedDraft) {
    if (blocked) return
    setOpen(false)
    try {
      const restoring = useDraft(localStorage, storageKey, store, target, row.id, row)
      input.current?.focus()
      const consumed = await restoring
      if (!mounted.current) return
      if (!consumed)
        report('Kept the saved copy because draft sync is unavailable or the message changed.')
    } catch {
      if (!mounted.current) return
      report('Could not confirm restoration. Check the composer and saved drafts.')
    }
    reload()
  }
  const count = rows.filter((row) => !row.hidden).length
  const empty = !populated(state.drafts[target.id]?.draft)
  if (target.incognito || (!open && (!empty || !count))) return null
  const filtered = open ? filterSaved(rows, hidden, query) : []
  return (
    <>
      {empty && count > 0 && (
        <Badge type="button" aria-label="View drafts" onClick={show}>
          {count}
        </Badge>
      )}
      {open && (
        <AlertDialog.Root open onOpenChange={setOpen}>
          <AlertDialog.Viewport>
            <AlertDialog.Backdrop className={styles.scrim} onClick={() => setOpen(false)} />
            <AlertDialog.Popup
              className={styles.card}
              onKeyDown={(e) => {
                if (e.key === 'Escape' && !e.nativeEvent.isComposing) {
                  e.preventDefault()
                  if (editing) {
                    e.stopPropagation()
                    setEditing(null)
                    return
                  }
                  e.stopPropagation()
                  setOpen(false)
                }
              }}
            >
              <AlertDialog.Title className={styles.header}>Drafts</AlertDialog.Title>

              <div className={styles.line}>
                <Input
                  className={styles.field}
                  autoFocus
                  aria-label="Search drafts"
                  placeholder="Search drafts"
                  value={query}
                  onValueChange={setQuery}
                  disabled={!!editing}
                />
                <Menu.Root>
                  <Menu.Trigger
                    className={menu.taskMenuItem}
                    aria-label="Draft visibility"
                    disabled={!!editing}
                  >
                    {hidden ? 'Hidden' : 'Drafts'}
                  </Menu.Trigger>
                  <Menu.Popup className={menu.taskMenu}>
                    <Menu.Item className={menu.taskMenuItem} onClick={() => setHidden(false)}>
                      Drafts
                    </Menu.Item>
                    <Menu.Item className={menu.taskMenuItem} onClick={() => setHidden(true)}>
                      Hidden ({rows.length - count})
                    </Menu.Item>
                  </Menu.Popup>
                </Menu.Root>
              </div>
              {error && <div role="alert">{error}</div>}
              {!filtered.length && (
                <div role="status">
                  {query.trim() ? 'No matching drafts' : hidden ? 'No hidden drafts' : 'No drafts'}
                </div>
              )}
              {filtered.map((row) =>
                editing?.id === row.id ? (
                  <div key={row.id} className={styles.editor}>
                    <TextArea
                      autoFocus
                      aria-label="Edit draft"
                      className={styles.field}
                      value={text}
                      onValueChange={setText}
                    />
                    <div className={styles.line}>
                      <Row type="button" onClick={() => setEditing(null)}>
                        Cancel
                      </Row>
                      <Row type="button" onClick={() => apply(editing, { type: 'edit', text })}>
                        Save
                      </Row>
                    </div>
                  </div>
                ) : (
                  <div key={row.id} className={styles.line}>
                    <Row
                      type="button"
                      disabled={blocked || !empty || !!editing}
                      onClick={() => void restore(row)}
                    >
                      {row.draft.text ||
                        row.draft.attachments?.map((a) => a.name).join(', ') ||
                        'Annotations'}
                    </Row>
                    <Menu.Root>
                      <Menu.Trigger
                        aria-label="Draft actions"
                        className={pane.trigger}
                        disabled={!!editing}
                      >
                        <svg
                          width="13"
                          height="13"
                          viewBox="0 0 24 24"
                          fill="currentColor"
                          aria-hidden="true"
                        >
                          <circle cx="12" cy="5" r="2" />
                          <circle cx="12" cy="12" r="2" />
                          <circle cx="12" cy="19" r="2" />
                        </svg>
                      </Menu.Trigger>
                      <Menu.Popup className={menu.taskMenu}>
                        <Menu.Item
                          className={menu.taskMenuItem}
                          onClick={() => {
                            setEditing(row)
                            setText(row.draft.text ?? '')
                          }}
                        >
                          Edit
                        </Menu.Item>
                        <Menu.Item
                          className={menu.taskMenuItem}
                          onClick={() => apply(row, { type: 'visibility', hidden: !hidden })}
                        >
                          {hidden ? 'Unhide' : 'Hide'}
                        </Menu.Item>
                        <Menu.Item
                          className={menu.taskMenuItem}
                          disabled={blocked || !empty}
                          onClick={() => void restore(row)}
                        >
                          Use draft
                        </Menu.Item>
                        <Menu.Item
                          className={menu.taskMenuItem}
                          onClick={() => apply(row, { type: 'delete' })}
                        >
                          Delete
                        </Menu.Item>
                      </Menu.Popup>
                    </Menu.Root>
                  </div>
                ),
              )}
              <Row type="button" onClick={() => setOpen(false)}>
                Cancel
              </Row>
            </AlertDialog.Popup>
          </AlertDialog.Viewport>
        </AlertDialog.Root>
      )}
    </>
  )
}
