import { useContext, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react'
import { AlertDialog, Input } from 'one/ui'
import { createButton } from 'onyxia/pandacss'
import { DesktopLanguage, desktopText } from './desktop-language'
import { commandIcons } from './command-icons'
import { paletteKey } from './palette-navigation'
import type { SyncProject } from './palette-sync'
import {
  backupRows,
  backupConfirmation,
  inspectBackup,
  changeBackup,
  type BackupRow,
  type BackupSelection,
  type BackupChange,
} from './merge-submit-backup'
import palette from './command-palette.style'
import panel from './git-panel.style'
import styles from './merge-submit-backup-picker.style'

const Row = createButton(() => palette.row)
const Enable = createButton(() => panel.confirm)

export function BackupPicker({
  projects,
  home,
  notify,
  close,
  back,
}: {
  projects: SyncProject[]
  home: string | null
  notify(message: string): void
  close(): void
  back(): void
}) {
  const locale = useContext(DesktopLanguage)
  const [project, setProject] = useState<SyncProject>()
  const [selection, setSelection] = useState<BackupSelection>()
  const [confirm, ask] = useState<Extract<BackupChange, { type: 'enable' }>>()
  const [query, setQuery] = useState('')
  const [index, select] = useState(0)
  const [pending, setPending] = useState(false)
  const [error, setError] = useState('')
  const input = useRef<HTMLInputElement>(null)
  const buttons = useRef<Array<HTMLButtonElement | null>>([])
  const generation = useRef(0)
  const busy = useRef(false)
  const [opened] = useState(() => performance.now())
  const remote = selection?.remote
  const rows = useMemo(
    () => (project && !selection ? [] : backupRows(projects, selection, query, locale, home)),
    [projects, selection, project, query, locale, home],
  )
  const prompt = desktopText(
    locale,
    remote
      ? 'command_palette.backup_branch'
      : project
        ? 'command_palette.backup_remotes'
        : 'command_palette.backup_projects',
  )
  const warning = project && confirm && backupConfirmation(project, confirm.target, locale)
  useLayoutEffect(
    () => () => {
      generation.current++
    },
    [],
  )
  useEffect(() => {
    if (!confirm) input.current?.focus()
  }, [project, remote, confirm])
  useEffect(() => {
    buttons.current[index]?.scrollIntoView({ block: 'nearest' })
  }, [index, rows])
  function reset() {
    generation.current++
    busy.current = false
    setPending(false)
    setQuery('')
    select(0)
    setError('')
    ask(undefined)
  }
  function escape() {
    reset()
    if (selection?.remote) setSelection({ project: selection.project, info: selection.info })
    else if (project) {
      setSelection(undefined)
      setProject(undefined)
    } else back()
  }
  async function request(owner: SyncProject, change?: BackupChange) {
    if (busy.current) return
    busy.current = true
    const version = ++generation.current
    const active = () => generation.current === version
    setProject(owner)
    ask(undefined)
    setError('')
    setPending(true)
    try {
      let info
      if (change && selection) {
        const result = await changeBackup(selection, change, locale, active)
        if (!active() || !result) return
        notify(result.message)
        info = result.info
        setSelection(undefined)
      }
      setQuery('')
      select(0)
      info ??= await inspectBackup(owner, locale)
      if (active()) setSelection({ project: owner, info })
    } catch (cause) {
      if (active())
        setError(
          cause instanceof Error
            ? cause.message
            : desktopText(locale, 'command_palette.backup_unavailable'),
        )
    } finally {
      if (active()) {
        busy.current = false
        setPending(false)
      }
    }
  }
  function choose({ action }: BackupRow) {
    if (busy.current || confirm) return
    if (action.type === 'project') return void request(action.project)
    if (!selection) return
    if (action.type === 'remote') {
      reset()
      setSelection({ ...selection, remote: action.remote })
    } else if (action.type === 'enable') ask(action)
    else void request(selection.project, action)
  }
  return (
    <>
      <div className={palette.overlay} onClick={close}>
        <section
          role="dialog"
          aria-modal="true"
          aria-label={prompt}
          className={palette.dialog}
          onClick={(event) => event.stopPropagation()}
          onKeyDown={(event) => {
            if (confirm) return
            const action = paletteKey(
              event,
              event.nativeEvent.isComposing,
              performance.now() - opened,
              index,
              rows.length,
            )
            if (action === null) return
            event.preventDefault()
            event.stopPropagation()
            if (action === 'dismiss') escape()
            else if (typeof action === 'number') select(action)
            else if (action === 'confirm' && !event.repeat && rows[index]) choose(rows[index])
          }}
        >
          <Input
            ref={input}
            className={palette.input}
            value={query}
            aria-label={prompt}
            placeholder={prompt}
            readOnly={pending}
            onValueChange={(value) => {
              setQuery(value)
              select(0)
            }}
          />
          <div role="listbox" aria-label={prompt} className={palette.list}>
            {pending ? (
              <div role="status" className={palette.empty}>
                {desktopText(locale, 'command_palette.loading_sessions')}
              </div>
            ) : (
              rows.map((row, position) => (
                <Row
                  key={position}
                  type="button"
                  role="option"
                  tabIndex={-1}
                  ref={(element) => {
                    buttons.current[position] = element
                  }}
                  aria-selected={position === index}
                  onMouseEnter={() => select(position)}
                  onClick={() => choose(row)}
                >
                  <span className={palette.removal}>
                    {commandIcons.git_branch(14)}
                    {row.label}
                  </span>
                  <span className={palette.detail}>{row.detail}</span>
                </Row>
              ))
            )}
            {error && (
              <div role="alert" className={palette.empty}>
                {error}
              </div>
            )}
            {!pending && !error && !rows.length && (
              <div className={palette.empty}>
                {project && !query ? (
                  <>
                    <div>{desktopText(locale, 'command_palette.backup_no_remotes')}</div>
                    <div className={palette.detail}>
                      {desktopText(locale, 'command_palette.backup_no_remotes_hint')}
                    </div>
                  </>
                ) : (
                  desktopText(locale, 'command_palette.no_results')
                )}
              </div>
            )}
          </div>
        </section>
      </div>
      {confirm && project && warning && (
        <AlertDialog.Root
          open
          onOpenChange={(open) => {
            if (!open) ask(undefined)
          }}
        >
          <AlertDialog.Viewport>
            <AlertDialog.Backdrop />
            <AlertDialog.Popup
              className={panel.confirmCard}
              onKeyDown={(event) => {
                event.stopPropagation()
                if (event.key === 'Escape' && !event.nativeEvent.isComposing) ask(undefined)
              }}
            >
              <AlertDialog.Title className={panel.confirmTitle}>{warning.title}</AlertDialog.Title>
              <AlertDialog.Description className={styles.detail}>
                {warning.detail}
              </AlertDialog.Description>
              <div className={panel.confirmActions}>
                <AlertDialog.Close autoFocus className={panel.cancel}>
                  {desktopText(locale, 'common.cancel')}
                </AlertDialog.Close>
                <Enable onClick={() => void request(project, confirm)}>
                  {desktopText(locale, 'command_palette.backup_enable')}
                </Enable>
              </div>
            </AlertDialog.Popup>
          </AlertDialog.Viewport>
        </AlertDialog.Root>
      )}
    </>
  )
}
