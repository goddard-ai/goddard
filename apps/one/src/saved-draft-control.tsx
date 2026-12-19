import { useState, useRef, useEffect, type RefObject } from 'react'
import { AlertDialog } from 'one/ui'
import { createButton } from 'onyxia/pandacss'
import { useSnapshot } from 'onyxia/valtio'
import { registerSaveComposer } from './palette-save'
import { populated, readSaved, parkDraft, useDraft, type SavedDraft } from './saved-drafts'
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
  async function restore(id: string) {
    if (blocked) return
    setOpen(false)
    try {
      const restoring = useDraft(localStorage, storageKey, store, target, id)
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
  if (!rows.length || target.incognito || (!open && populated(state.drafts[target.id]?.draft)))
    return null
  return (
    <>
      <Badge type="button" aria-label="View drafts" onClick={() => setOpen(true)}>
        {rows.length}
      </Badge>
      {open && (
        <AlertDialog.Root open onOpenChange={setOpen}>
          <AlertDialog.Viewport>
            <AlertDialog.Backdrop className={styles.scrim} onClick={() => setOpen(false)} />
            <AlertDialog.Popup
              className={styles.card}
              onKeyDown={(e) => {
                if (e.key === 'Escape') {
                  e.stopPropagation()
                  setOpen(false)
                }
              }}
            >
              <AlertDialog.Title className={styles.header}>Drafts</AlertDialog.Title>
              {rows.map(({ id, draft }) => (
                <Row type="button" key={id} disabled={blocked} onClick={() => void restore(id)}>
                  {draft.text || draft.attachments?.map((a) => a.name).join(', ') || 'Annotations'}
                </Row>
              ))}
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
