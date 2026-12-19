import { AlertDialog, Input } from 'one/ui'
import { useSnapshot } from 'onyxia/valtio'
import { useEffect, useRef, useState } from 'react'
import type { createDesktopWorkspaceCatalogs } from './desktop-workspace-catalogs'
import type { RemoteHost } from './remote-hosts'
import { editedHost, hostFields, type HostFields } from './remote-host-editor'
import {
  readMacRemoteHostSettings,
  readMacSshAliases,
  updateMacRemoteHost,
} from './remote-hosts.macos'
import styles from './remote-host-settings.style'

export type WorkspaceCatalogs = ReturnType<typeof createDesktopWorkspaceCatalogs>
const status = {
  connecting: 'Connecting',
  connected: 'Connected',
  offline: 'Disconnected',
  error: 'Error',
}

function Icon({ name }: { name: 'server' | 'edit' | 'remove' | 'retry' | 'eye' | 'hide' }) {
  return (
    <svg
      width="14"
      height="14"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="2"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      {name === 'server' && (
        <>
          <rect x="2" y="2" width="20" height="8" rx="2" />
          <rect x="2" y="14" width="20" height="8" rx="2" />
          <path d="M6 6h.01M6 18h.01" />
        </>
      )}
      {name === 'edit' && <path d="m15 5 4 4M3 21l5-1L21 7a2.83 2.83 0 0 0-4-4L4 16z" />}
      {name === 'remove' && <path d="M3 6h18M9 6V3h6v3M5 6l1 15h12l1-15M10 10v7m4-7v7" />}
      {name === 'retry' && <path d="M21 12a9 9 0 1 1-2.6-6.4L21 8M21 3v5h-5" />}
      {(name === 'eye' || name === 'hide') && (
        <>
          <path d="M2 12Q12 -5 22 12Q12 29 2 12Z" />
          <circle cx="12" cy="12" r="3" />
        </>
      )}
      {name === 'hide' && <path d="M2 2l20 20" />}
    </svg>
  )
}

export function RemoteHostSettings({
  catalogs,
  close,
}: {
  catalogs: WorkspaceCatalogs
  close(): void
}) {
  const hosts = useSnapshot(catalogs.state).hosts
  const token = useRef('')
  const [records, setRecords] = useState<{ id: string; name: string; endpoint: string }[]>([])
  function list(hosts: RemoteHost[]) {
    setRecords(
      hosts.map(({ id, name, transport }) => ({
        id,
        name,
        endpoint: transport.kind === 'ssh' ? transport.destination : transport.address,
      })),
    )
  }
  const [aliases, setAliases] = useState<string[]>([])
  const [editor, setEditor] = useState<{ id?: string; fields: HostFields } | null>({
    fields: hostFields(),
  })
  const [error, setError] = useState('')
  const [reveal, setReveal] = useState(false)
  useEffect(() => {
    try {
      list(readMacRemoteHostSettings())
    } catch {
      setError('Could not read remote host settings.')
    }
    try {
      setAliases(readMacSshAliases())
    } catch {}
  }, [])
  function edit(id?: string) {
    let host: RemoteHost | undefined
    if (id) {
      try {
        host = readMacRemoteHostSettings().find((item) => item.id === id)
        if (!host) throw new Error()
      } catch {
        setError('Could not read remote host settings.')
        return
      }
    }
    const fields = hostFields(host)
    token.current = fields.token
    fields.token = ''

    setReveal(false)
    setError('')
    setEditor({ id, fields })
  }
  function apply(id: string, host: RemoteHost | null) {
    try {
      const next = updateMacRemoteHost(id, host)
      list(next)
      token.current = ''
      setEditor(null)
      setError('')
      void catalogs
        .applyHostEdit(next, id)
        .catch(() => setError('Could not connect to the remote host.'))
    } catch {
      setError('Could not save remote host settings.')
    }
  }
  function save() {
    if (!editor) return
    try {
      const record = editedHost({ ...editor.fields, token: token.current }, editor.id)
      apply(record.id, record)
    } catch {
      setError(
        editor.fields.kind === 'ssh'
          ? 'Enter an SSH destination.'
          : 'Enter both an address and a token.',
      )
    }
  }
  function field(key: Exclude<keyof HostFields, 'kind'>, label: string, placeholder: string) {
    if (!editor) return null
    return (
      <div key={key}>
        <div className={styles.label}>{label}</div>
        <div className={styles.field}>
          <Input
            autoFocus={key === 'name'}
            aria-label={label}
            className={styles.input}
            placeholder={placeholder}
            type={key === 'token' && !reveal ? 'password' : 'text'}
            value={key === 'token' ? undefined : editor.fields[key]}
            defaultValue={key === 'token' ? token.current : undefined}
            onValueChange={(value) => {
              if (key === 'token') token.current = value
              else
                setEditor(
                  (current) =>
                    current && { ...current, fields: { ...current.fields, [key]: value } },
                )
            }}
            onKeyDown={(event) => {
              if (event.key === 'Enter' && !event.nativeEvent.isComposing) {
                event.preventDefault()
                save()
              }
            }}
          />
          {key === 'token' && (
            <button
              type="button"
              aria-label={reveal ? 'Hide token' : 'Show token'}
              className={styles.icon}
              onClick={() => setReveal(!reveal)}
            >
              <Icon name={reveal ? 'hide' : 'eye'} />
            </button>
          )}
        </div>
      </div>
    )
  }
  return (
    <AlertDialog.Root
      open
      onOpenChange={(open) => {
        if (!open) close()
      }}
    >
      <AlertDialog.Viewport>
        <AlertDialog.Backdrop />
        <AlertDialog.Popup className={styles.card}>
          <div className={styles.row}>
            <Icon name="server" />
            <div className={styles.info}>
              <AlertDialog.Title className={styles.title}>Remote hosts</AlertDialog.Title>
              <AlertDialog.Description className={styles.description}>
                Connect to daemons running on other machines. Their projects and tasks appear
                alongside local ones, and work on them routes to the daemon that owns it.
              </AlertDialog.Description>
            </div>
          </div>
          {editor ? (
            <div className={styles.editor}>
              <div className={styles.label}>
                {editor.id ? 'Edit remote host' : 'New remote host'}
              </div>
              <div className={styles.label}>Connect via</div>
              <div className={styles.switcher}>
                {(['ssh', 'direct'] as const).map((kind) => (
                  <button
                    type="button"
                    key={kind}
                    className={styles.transport}
                    aria-pressed={kind === editor.fields.kind}
                    onClick={() => {
                      setError('')
                      setReveal(false)
                      setEditor({ ...editor, fields: { ...editor.fields, kind } })
                    }}
                  >
                    {kind === 'ssh' ? 'SSH' : 'WebSocket'}
                  </button>
                ))}
              </div>
              {field('name', 'Name', 'build-server')}
              {editor.fields.kind === 'ssh' ? (
                <>
                  {field('destination', 'SSH destination', 'user@host or an ssh config alias')}
                  <div className={styles.hint}>
                    A user@host destination or a Host alias from ~/.ssh/config. Goddard provisions
                    and forwards the daemon itself.
                  </div>
                  {!!aliases.length && (
                    <div className={styles.aliases}>
                      {aliases.map((destination, index) => (
                        <button
                          type="button"
                          className={styles.alias}
                          key={index}
                          onClick={() =>
                            setEditor({ ...editor, fields: { ...editor.fields, destination } })
                          }
                        >
                          {destination}
                        </button>
                      ))}
                    </div>
                  )}
                </>
              ) : (
                <>
                  {field('address', 'Address', 'ws://host.example.com:34123')}
                  {field('token', 'Token', 'Paste the daemon token')}
                </>
              )}
              {error && (
                <div role="alert" className={styles.error}>
                  {error}
                </div>
              )}
              <div className={styles.actions}>
                <button
                  type="button"
                  className={styles.button}
                  onClick={() => {
                    token.current = ''
                    setEditor(null)
                    setError('')
                  }}
                >
                  Cancel
                </button>
                <button type="button" className={styles.button} onClick={save}>
                  Save host
                </button>
              </div>
            </div>
          ) : (
            <>
              <div className={styles.actions}>
                <AlertDialog.Close className={styles.button}>Close</AlertDialog.Close>
                <button type="button" className={styles.button} onClick={() => edit()}>
                  Add host
                </button>
              </div>
              {error && (
                <div role="alert" className={styles.error}>
                  {error}
                </div>
              )}
              {records.map((host) => {
                const state = hosts[host.id]
                return (
                  <div key={host.id} className={styles.row}>
                    <Icon name="server" />
                    <div className={styles.info}>
                      <div className={styles.name}>
                        {host.name}{' '}
                        <span className={styles.status}>{status[state?.phase ?? 'offline']}</span>
                      </div>
                      <div className={styles.address}>{host.endpoint}</div>
                    </div>
                    {state?.phase !== 'connected' && (
                      <button
                        type="button"
                        className={styles.icon}
                        aria-label={'Reconnect ' + host.name}
                        onClick={() =>
                          void catalogs
                            .reconnectHost(host.id)
                            .catch(() => setError('Could not connect to the remote host.'))
                        }
                      >
                        <Icon name="retry" />
                      </button>
                    )}
                    <button
                      type="button"
                      className={styles.icon}
                      aria-label={'Edit remote host ' + host.name}
                      onClick={() => edit(host.id)}
                    >
                      <Icon name="edit" />
                    </button>
                    <button
                      type="button"
                      className={styles.icon}
                      aria-label={'Remove host ' + host.name}
                      onClick={() => apply(host.id, null)}
                    >
                      <Icon name="remove" />
                    </button>
                  </div>
                )
              })}
            </>
          )}
        </AlertDialog.Popup>
      </AlertDialog.Viewport>
    </AlertDialog.Root>
  )
}
