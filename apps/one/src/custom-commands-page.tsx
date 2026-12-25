import type { CustomCommand, CustomCommandIcon, WakuClient } from '@waku/client'
import { AlertDialog, Input, TextArea } from 'one/ui'
import { useEffect, useRef, useState } from 'react'
import { changeCustomCommand, loadCustomCommands } from './custom-commands'
import styles from './custom-commands-page.style'

const icons: CustomCommandIcon[] = [
  'terminal', 'command', 'zap', 'wrench', 'gauge', 'package', 'git_branch', 'git_hub',
  'folder', 'file', 'search', 'globe', 'server', 'cloud_upload', 'download', 'bot', 'sparkle',
  'star', 'target', 'queue', 'compose', 'chart', 'refresh', 'archive', 'bug', 'languages',
  'database', 'circle_check', 'beaker', 'git_merge', 'eye', 'pencil', 'folder_search',
  'file_text', 'lock', 'fork', 'brain',
]

type Edit = { original: CustomCommand | null; draft: CustomCommand }

function newCommand(): Edit {
  return {
    original: null,
    draft: { id: crypto.randomUUID(), icon: 'terminal', script: '', close_on_success: false },
  }
}

export function CustomCommandsPage({ client, create, close }: {
  client: WakuClient
  create: boolean
  close: () => void
}) {
  const [commands, setCommands] = useState<CustomCommand[] | null>(null)
  const [edit, setEdit] = useState<Edit | null>(() => create ? newCommand() : null)
  const [deleting, setDeleting] = useState<CustomCommand | null>(null)
  const [pending, setPending] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const generation = useRef(0)
  const busy = useRef(false)

  function report(cause: unknown) {
    setError(cause instanceof Error ? cause.message : 'Could not update custom commands.')
  }

  async function refresh() {
    const request = ++generation.current
    setError(null)
    setPending(true)
    try {
      const items = await loadCustomCommands(client)
      if (request === generation.current) setCommands(items)
    } catch (cause) {
      if (request === generation.current) report(cause)
    } finally {
      if (request === generation.current) setPending(false)
    }
  }
  useEffect(() => {
    busy.current = false
    setCommands(null)
    void refresh()
    return () => { generation.current++ }
  }, [client])

  function update(fields: Partial<CustomCommand>) {
    setEdit((state) => state && { ...state, draft: { ...state.draft, ...fields } })
  }

  async function save(draft: CustomCommand | null, original: CustomCommand | null) {
    if (busy.current || !client.connected) return
    busy.current = true
    setPending(true)
    setError(null)
    const request = ++generation.current
    const current = () => request === generation.current
    const normalized = draft && {
      ...draft,
      name: draft.name?.trim() || null,
      shell: draft.shell?.trim() || null,
    }
    try {
      const next = await changeCustomCommand(client, normalized, original, current)
      if (!current()) return
      setCommands(next)
      setEdit(null)
      setDeleting(null)
      if (create) close()
    } catch (cause) {
      if (current()) report(cause)
    } finally {
      if (current()) {
        busy.current = false
        setPending(false)
      }
    }
  }

  return (
    <AlertDialog.Root open onOpenChange={(open) => { if (!open && !busy.current) close() }}>
      <AlertDialog.Viewport>
        <AlertDialog.Backdrop />
        <AlertDialog.Popup className={styles.page}>
          <AlertDialog.Title>{edit ? edit.original ? 'Edit command' : 'New command' : 'Custom commands'}</AlertDialog.Title>
          {error && <div role="alert">{error}</div>}
          {edit ? (
            <div className={styles.fields}>
              <label className={styles.field}>
                Name
                <Input autoFocus readOnly={pending} value={edit.draft.name ?? ''} onValueChange={(name) => update({ name })} />
              </label>
              <label className={styles.field}>
                Icon
                <select disabled={pending} value={edit.draft.icon} onChange={(event) => {
                  const icon = icons.find((item) => item === event.target.value)
                  if (icon) update({ icon })
                }}>
                  {icons.map((icon) => <option key={icon} value={icon}>{icon.replaceAll('_', ' ')}</option>)}
                </select>
              </label>
              <label className={styles.field}>
                Shell
                <Input readOnly={pending} value={edit.draft.shell ?? ''} onValueChange={(shell) => update({ shell })} />
              </label>
              <label className={styles.field}>
                Script
                <TextArea readOnly={pending} className={styles.script} value={edit.draft.script} onValueChange={(script) => update({ script })} />
              </label>
              <label className={styles.row}>
                <input type="checkbox" disabled={pending} checked={edit.draft.close_on_success} onChange={(event) =>
                  update({ close_on_success: event.target.checked })} />
                Close tab on success
              </label>
              <div className={styles.row}>
                <button type="button" disabled={pending || !edit.draft.script.trim()} onClick={() => void save(edit.draft, edit.original)}>Save</button>
                <button type="button" disabled={pending} onClick={() => create ? close() : setEdit(null)}>Cancel</button>
              </div>
            </div>
          ) : (
            <>
              <button type="button" disabled={pending} onClick={() => setEdit(newCommand())}>New command</button>
              {commands?.length === 0 && <div>No custom commands</div>}
              {commands?.map((command) => (
                <div key={command.id} className={styles.row}>
                  <span className={styles.label}>{command.name?.trim() || command.script}</span>
                  <button type="button" disabled={pending} onClick={() => {
                    setDeleting(null)
                    setEdit({ original: command, draft: command })
                  }}>Edit</button>
                  <button type="button" disabled={pending} onClick={() => setDeleting(command)}>Delete</button>
                </div>
              ))}
              {deleting && (
                <div className={styles.row}>
                  <span className={styles.label}>Delete {deleting.name?.trim() || deleting.script}?</span>
                  <button type="button" disabled={pending} onClick={() => void save(null, deleting)}>Delete command</button>
                  <button type="button" disabled={pending} onClick={() => setDeleting(null)}>Cancel</button>
                </div>
              )}
              <div className={styles.row}>
                <button type="button" disabled={pending} onClick={() => void refresh()}>Refresh</button>
                <AlertDialog.Close disabled={pending}>Close</AlertDialog.Close>
              </div>
            </>
          )}
        </AlertDialog.Popup>
      </AlertDialog.Viewport>
    </AlertDialog.Root>
  )
}
