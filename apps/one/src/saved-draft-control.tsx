import { useContext, useState, useRef, useEffect, type RefObject } from 'react'
import menu from './desktop-home.style'
import { appearanceIcons } from './appearance-icons'
import { GitRowMenu } from './git-row-menu'
import { DesktopLanguage, desktopText } from './desktop-language'
import { sidebarAge } from './sidebar-age'
import { AlertDialog, Menu, Input, TextArea, Tooltip } from 'one/ui'
import { createButton } from 'onyxia/pandacss'
import { useSnapshot } from 'onyxia/valtio'
import { draftCommands, registerSaveComposer } from './palette-save'
import {
  changeSaved,
  undoSavedDraft,
  forgetSavedDraft,
  draftPreview,
  matchesSaved,
  type DraftChange,
  populated,
  projectDrafts,
  draftDestinations,
  restoreProjectDraft,
  observeDrafts,
  type DraftDirectory,
  type ProjectEntry,
  parkDraft,
} from './saved-drafts'
import transcript from './transcript-view.style'
import styles from './saved-draft-control.style'

const Card = createButton(() => styles.draft)
const Row = createButton(() => styles.row)

export function SavedDraftControl({
  store,
  target,
  storageKey,
  directory,
  project,
  input,
  blocked,
  report,
}: {
  store: Parameters<typeof parkDraft>[2]
  target: Parameters<typeof parkDraft>[3]
  storageKey: string
  directory: DraftDirectory
  project: string
  input: RefObject<HTMLElement | null>
  blocked: boolean
  report: (error: string | null) => void
}) {
  const locale = useContext(DesktopLanguage)
  const t = (key: Parameters<typeof desktopText>[1]) => desktopText(locale, key)
  const state = useSnapshot(store)
  const [rows, setRows] = useState<ProjectEntry[]>([])
  const [open, setOpen] = useState(false)
  const [hidden, setHidden] = useState(false)
  const [query, setQuery] = useState('')
  const [editing, setEditing] = useState<ProjectEntry | null>(null)
  const [text, setText] = useState('')
  const [error, setError] = useState('')
  const [now, setNow] = useState(Date.now)
  useEffect(() => {
    if (!open) return
    const timer = setInterval(() => setNow(Date.now()), 30000)
    return () => clearInterval(timer)
  }, [open])
  function show() {
    setNow(Date.now())
    reload()
    setEditing(null)
    setQuery('')
    setHidden(false)
    setError('')
    setOpen(true)
  }
  function apply(entry: ProjectEntry, change: DraftChange) {
    try {
      changeSaved(localStorage, entry.key, entry.saved, change)
      if (change.type === 'delete') forgetSavedDraft(store, entry.key, entry.saved.id)
      setEditing(null)
      setError('')
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : 'Could not update draft.')
    }
  }
  const editor = useRef<HTMLDivElement>(null)
  useEffect(() => {
    if (!open || !editing) return
    function commitOutside(event: Event) {
      if (!editing || !editor.current || editor.current.contains(event.target as Node)) return
      const modal = (event.target as Element | null)?.closest?.(
        'dialog, [role="dialog"], [role="alertdialog"]',
      )
      if (modal && !modal.contains(editor.current)) return
      apply(editing, { type: 'edit', text })
    }
    document.addEventListener('pointerdown', commitOutside, true)
    return () => document.removeEventListener('pointerdown', commitOutside, true)
  }, [open, editing, text, store])
  const mounted = useRef(false)
  useEffect(() => {
    mounted.current = true
    return () => {
      mounted.current = false
    }
  }, [])
  function reload() {
    try {
      setRows(
        projectDrafts(localStorage, storageKey, () =>
          report('Some saved drafts could not be read.'),
        ),
      )
    } catch {
      report('Could not read saved drafts.')
    }
  }
  useEffect(() => {
    if (target.incognito) return
    reload()
    return observeDrafts(reload)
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
  const resolve = open ? draftDestinations(directory, project, locale) : null
  function destination(entry: ProjectEntry) {
    return resolve?.(entry.slot)
  }
  function unavailable(entry: ProjectEntry) {
    const to = destination(entry)
    return (
      blocked ||
      !!editing ||
      !to ||
      populated(state.drafts[to.target.id]?.draft) ||
      !!state.sending[to.target.id] ||
      !!state.uncertain[to.target.id]
    )
  }
  async function restore(entry: ProjectEntry) {
    const to = destination(entry)
    if (!to || unavailable(entry)) return
    try {
      const same = to.target.id === target.id
      const restoring = restoreProjectDraft(localStorage, store, entry, directory, storageKey)
      setOpen(false)
      if (same) input.current?.focus()
      const consumed = await restoring
      if (!mounted.current) return
      if (!consumed)
        report('Kept the saved copy because draft sync is unavailable or the message changed.')
    } catch {
      if (!mounted.current) return
      report('Could not confirm restoration. Check the composer and saved drafts.')
    }
  }
  const count = rows.filter((row) => !row.saved.hidden).length
  const empty = !populated(state.drafts[target.id]?.draft)
  if (target.incognito || (!open && (!empty || !count))) return null
  const filtered = open
    ? rows.filter((entry) =>
        matchesSaved(
          entry.saved,
          hidden,
          query.trim().toLowerCase(),
          destination(entry)?.label ?? directory.name,
        ),
      )
    : []
  return (
    <>
      {empty && count > 0 && (
        <Tooltip.Root>
          <Tooltip.Trigger
            className={styles.badge}
            aria-label={t('drafts.view_tooltip')}
            onClick={show}
          >
            {count}
          </Tooltip.Trigger>
          <Tooltip.Popup className={transcript.tooltip} side="top">
            {t('drafts.view_tooltip')}
          </Tooltip.Popup>
        </Tooltip.Root>
      )}
      {open && (
        <AlertDialog.Root
          open
          onOpenChange={(next) => {
            if (!editing) setOpen(next)
          }}
        >
          <AlertDialog.Viewport>
            <AlertDialog.Backdrop
              className={styles.scrim}
              onClick={() => {
                if (!editing) setOpen(false)
              }}
            />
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
              <div className={styles.toolbar}>
                <AlertDialog.Title className={styles.heading}>
                  {t('drafts.title')}
                </AlertDialog.Title>
                <Menu.Root>
                  <Menu.Trigger className={styles.chip} disabled={!!editing}>
                    {hidden ? appearanceIcons.hide(13) : appearanceIcons.compose(13)}
                    {t(hidden ? 'drafts.view_hidden' : 'drafts.view_drafts')}
                  </Menu.Trigger>
                  <Menu.Popup className={menu.taskMenu}>
                    <Menu.Item className={menu.taskMenuItem} onClick={() => setHidden(false)}>
                      {appearanceIcons.compose(13)}
                      {t('drafts.view_drafts')}
                    </Menu.Item>
                    <Menu.Item className={menu.taskMenuItem} onClick={() => setHidden(true)}>
                      {appearanceIcons.hide(13)}
                      {t('drafts.view_hidden')}
                      {rows.length > count && ' · ' + (rows.length - count)}
                    </Menu.Item>
                  </Menu.Popup>
                </Menu.Root>
                <Input
                  className={styles.search}
                  autoFocus
                  aria-label={t('drafts.search')}
                  placeholder={t('drafts.search')}
                  value={query}
                  onValueChange={setQuery}
                  disabled={!!editing}
                />
              </div>
              {error && <div role="alert">{error}</div>}
              {!filtered.length && (
                <div role="status" className={styles.status}>
                  {appearanceIcons.compose(16)}
                  <span>
                    {t(
                      query.trim()
                        ? 'drafts.no_match'
                        : hidden
                          ? 'drafts.empty_hidden'
                          : 'drafts.empty_title',
                    )}
                  </span>
                  <span className={styles.hint}>
                    {t(
                      query.trim()
                        ? 'drafts.no_match_hint'
                        : hidden
                          ? 'drafts.empty_hidden_hint'
                          : 'drafts.empty_hint',
                    )}
                  </span>
                </div>
              )}
              <div className={styles.list}>
                {filtered.map((entry) => {
                  const row = entry.saved
                  const key = JSON.stringify([entry.key, row.id])
                  const label = destination(entry)?.label ?? directory.name
                  const header = (
                    <span className={styles.meta}>
                      <span className={styles.context}>{label}</span>
                      <span>{sidebarAge(row.created_at * 1000, now, locale)}</span>
                    </span>
                  )
                  if (editing?.key === entry.key && editing.saved.id === row.id)
                    return (
                      <div ref={editor} key={key} className={styles.editor}>
                        {header}
                        <TextArea
                          autoFocus
                          aria-label={t('drafts.edit_placeholder')}
                          className={styles.field}
                          value={text}
                          onValueChange={setText}
                        />
                        <div className={styles.line}>
                          <Row type="button" onClick={() => setEditing(null)}>
                            {t('drafts.edit_cancel')}
                          </Row>
                          <Row
                            type="button"
                            className={styles.save}
                            onClick={() => apply(editing, { type: 'edit', text })}
                          >
                            {t('drafts.edit_save')}
                          </Row>
                        </div>
                      </div>
                    )
                  const preview = draftPreview(row.draft.text ?? '')
                  const attachments = row.draft.attachments?.length ?? 0
                  const disabled = unavailable(entry)
                  return (
                    <GitRowMenu
                      key={key}
                      label={label}
                      actions={[
                        {
                          label: t('drafts.menu.edit'),
                          icon: appearanceIcons.edit(14),
                          disabled: !!editing,
                          run: () => {
                            setEditing(entry)
                            setText(row.draft.text ?? '')
                          },
                        },
                        {
                          label: t(hidden ? 'drafts.menu.unhide' : 'drafts.menu.hide'),
                          icon: hidden
                            ? appearanceIcons.reviewRequired(14)
                            : appearanceIcons.hide(14),
                          disabled: !!editing,
                          run: () => apply(entry, { type: 'visibility', hidden: !hidden }),
                        },
                        {
                          label: t('drafts.menu.use'),
                          icon: appearanceIcons.compose(14),
                          disabled,
                          run: () => void restore(entry),
                        },
                        {
                          label: t('drafts.menu.delete'),
                          icon: appearanceIcons.trash(14),
                          separatorBefore: true,
                          disabled: !!editing,
                          run: () => apply(entry, { type: 'delete' }),
                        },
                      ]}
                    >
                      <Card
                        type="button"
                        aria-disabled={disabled}
                        onClick={() => {
                          if (!disabled) void restore(entry)
                        }}
                      >
                        {header}
                        <span className={styles.body}>
                          {preview && <span>{preview}</span>}
                          {attachments > 0 && (
                            <span className={styles.attachments}>
                              {appearanceIcons.paperclip(11)}
                              {desktopText(locale, 'drafts.attachments', { count: attachments })}
                            </span>
                          )}
                        </span>
                      </Card>
                    </GitRowMenu>
                  )
                })}
              </div>
              <Row type="button" disabled={!!editing} onClick={() => setOpen(false)}>
                {t('drafts.edit_cancel')}
              </Row>
            </AlertDialog.Popup>
          </AlertDialog.Viewport>
        </AlertDialog.Root>
      )}
    </>
  )
}
