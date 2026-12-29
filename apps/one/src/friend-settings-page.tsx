import { SettingTitle } from './setting-title'
import {
  Fragment,
  useEffect,
  useMemo,
  useLayoutEffect,
  useRef,
  useState,
  type ReactNode,
} from 'react'
import type { Command, FriendsState, FriendInfo, WakuClient } from '@waku/client'
import { One } from 'one'
import { AlertDialog, Input, Menu } from 'one/ui'
import { createButton } from 'onyxia/pandacss'
import { activeTransfer, transferStatus, revealTransfer, type FileOffer } from './friend-transfers'
import { FriendSyncAlertCard } from './friend-sync-alert-card'
import { alertKey, type ResolveSyncAlert } from './friend-sync-alerts'
import { FriendSharingPanel } from './friend-sharing-panel'
import type { ShareProject } from './friend-sharing'
import { FriendFileDialog } from './friend-file-dialog'
import { pickFriendFile } from './attachment-picker.macos'
import { revealWorkspacePath } from './workspace-tree-actions.macos'
import { watchFriends } from './friend-messages'
import {
  friendCards,
  friendRequest,
  friendRows,
  matchingContacts,
  requestTitle,
  sameFriend,
  friendStatus,
} from './friend-settings'
import styles from './friend-settings-page.style'
import menu from './workspace-menu.style'
import dialog from './archive-dialog.style'

const Button = createButton(() => styles.button)
const icons = {
  name: 'M15 5l4 4M3 21l5-1L21 7a3 3 0 0 0-4-4L4 16Z',
  code: 'M9 9h12v12H9zM5 15H3V3h12v2',
  add: 'M15 21a7 7 0 0 0-14 0M12 7a4 4 0 1 1-8 0 4 4 0 1 1 8 0M19 8v8m-4-4h8',
  user: 'M20 21a8 8 0 0 0-16 0M17 8a5 5 0 1 1-10 0 5 5 0 1 1 10 0',
  copied: 'M20 6 9 17l-5-5',
}
function Icon({ name, size = 16 }: { name: keyof typeof icons; size?: number }) {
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
      <path d={icons[name]} />
    </svg>
  )
}
function Card({
  field,
  children,
  onVisit,
}: {
  field: keyof typeof friendCards
  children?: ReactNode
  onVisit?(): void
}) {
  const [title, hint] = friendCards[field]
  return (
    <section className={styles.card}>
      <h2 className={styles.title}>
        <Icon name={field} />
        <SettingTitle target={field} onVisit={onVisit}>
          {title}
        </SettingTitle>
      </h2>
      <div className={styles.hint}>{hint}</div>
      {children && <div className={styles.row}>{children}</div>}
    </section>
  )
}

export function useFriendSettings(client: WakuClient | null, query: string) {
  const [state, setState] = useState<FriendsState | null>(null)
  const [failed, setFailed] = useState(false)
  const [visit, setVisit] = useState(0)
  const [reload, setReload] = useState(0)
  useLayoutEffect(() => {
    setState(null)
    setFailed(false)
    if (!client) return
    return watchFriends(
      client,
      (next) => {
        if (!next) setVisit((n) => n + 1)
        setState(next)
        setFailed(false)
      },
      () => setFailed(true),
    )
  }, [client, reload])
  const contacts = useMemo(() => matchingContacts(query, state), [query, state])
  const rows = friendRows(query, contacts)
  return { state, failed, visit, retry: () => setReload((n) => n + 1), contacts, rows }
}

export function FriendSettingsPage({
  feed,
  client,
  query,
  local,
  openChat,
  resolveAlert,
  projects,
  pairing,
}: {
  resolveAlert: ResolveSyncAlert
  projects: readonly ShareProject[]
  pairing: { requests: ReactNode; devices: ReactNode }
  local: boolean
  openChat(id: string): Promise<boolean>
  feed: ReturnType<typeof useFriendSettings>
  client: WakuClient | null
  query: string
}) {
  const { state, failed, visit, retry } = feed
  if (!client || !client.connected) return <div role="status">Offline</div>
  if (failed)
    return (
      <div className={styles.column}>
        <Button type="button" onClick={retry}>
          Could not load Friends. Retry
        </Button>
        {pairing.requests}
        {pairing.devices}
      </div>
    )
  if (!state) return <div role="status">Loading…</div>
  return (
    <Contacts
      resolveAlert={resolveAlert}
      projects={projects}
      pairing={pairing}
      local={local}
      openChat={openChat}
      feed={feed}
      key={visit}
      state={state}
      client={client}
      query={query}
    />
  )
}

function Contacts({
  feed,
  client,
  state,
  query,
  local,
  openChat,
  resolveAlert,
  projects,
  pairing,
}: {
  resolveAlert: ResolveSyncAlert
  projects: readonly ShareProject[]
  pairing: { requests: ReactNode; devices: ReactNode }
  local: boolean
  openChat(id: string): Promise<boolean>
  client: WakuClient
  feed: ReturnType<typeof useFriendSettings>
  state: FriendsState
  query: string
}) {
  const { rows, contacts } = feed
  const searching = !!query.trim()
  const [profile, setProfile] = useState(false)
  const [adding, setAdding] = useState(false)
  const [name, setName] = useState<string>()
  const [code, setCode] = useState('')
  const [copied, setCopied] = useState(false)
  const [error, setError] = useState('')
  const [busy, setBusy] = useState(false)
  const [editing, setEditing] = useState<{ id: string; value: string }>()
  const [offer, setOffer] = useState<FileOffer>()
  const latest = useRef(state)
  useLayoutEffect(() => {
    latest.current = state
  }, [state])
  async function pick(friend: FriendInfo) {
    if (!local || pending.current) return
    pending.current = true
    setBusy(true)
    setError('')
    try {
      const file = await pickFriendFile()
      if (file && active.current && client.connected && sameFriend(latest.current.friends, friend))
        setOffer({ ...file, friend })
    } catch {
      if (active.current) setError('Could not select a file or folder.')
    } finally {
      pending.current = false
      if (active.current) setBusy(false)
    }
  }
  useEffect(() => {
    if (offer && (!local || !sameFriend(state.friends, offer.friend))) setOffer(undefined)
  }, [offer, state, local])
  const [sharing, setSharing] = useState<string>()
  const [remove, setRemove] = useState<FriendInfo>()
  const pending = useRef(false)
  const active = useRef(false)
  useLayoutEffect(() => {
    active.current = true
    return () => {
      active.current = false
    }
  }, [])
  useEffect(() => {
    if (!copied) return
    const timer = setTimeout(() => setCopied(false), 2000)
    return () => clearTimeout(timer)
  }, [copied])
  useEffect(() => {
    if (sharing && !state.friends.some((f) => f.nodeId === sharing)) setSharing(undefined)
    if (remove && !sameFriend(state.friends, remove)) setRemove(undefined)
    if (editing && !state.friends.some((f) => f.nodeId === editing.id)) setEditing(undefined)
  }, [state, remove, editing, sharing])
  async function run(command: Command, done?: () => void) {
    if (!active.current || pending.current || !client.connected) return
    pending.current = true
    setBusy(true)
    setError('')
    try {
      const result = await client.request(command)
      if (result.type !== 'ack') throw new Error('Unexpected reply')
      if (active.current) done?.()
    } catch {
      if (active.current)
        setError('Could not confirm the change. Check Friends before trying again.')
    } finally {
      pending.current = false
      if (active.current) setBusy(false)
    }
  }
  async function copy() {
    setError('')
    try {
      if (!(await One.Clipboard.setString(state.friendCode)))
        throw new Error('Clipboard unavailable')
      setCopied(true)
    } catch {
      setError('Could not copy friend code.')
    }
  }
  const saveName = () =>
    void run({ type: 'setFriendDisplayName', name: (name ?? state.displayName).trim() }, () =>
      setName(undefined),
    )
  const send = () => {
    const request = friendRequest(code, state)
    if (request) void run(request, () => setCode(''))
  }
  const copyButton = (
    <Button type="button" disabled={!state.friendCode} onClick={() => void copy()}>
      <SettingTitle target="code">{copied ? 'Copied' : 'Copy my code'}</SettingTitle>
      <Icon name={copied ? 'copied' : 'code'} size={12} />
    </Button>
  )
  return (
    <div className={styles.column}>
      {error && <div role="alert">{error}</div>}
      <FriendSyncAlertCard
        alerts={state.syncAlerts}
        query={query}
        busy={busy}
        run={(command) => {
          if (latest.current === state) void run(command)
        }}
        resolve={(alert) => {
          if (pending.current) return
          pending.current = true
          setBusy(true)
          setError('')
          void resolveAlert(
            alert,
            () =>
              active.current &&
              latest.current.syncAlerts.some((row) => alertKey(row) === alertKey(alert)),
          )
            .catch((cause) => {
              if (active.current)
                setError(cause instanceof Error ? cause.message : 'Could not resolve the conflict.')
            })
            .finally(() => {
              pending.current = false
              if (active.current) setBusy(false)
            })
        }}
      />
      {!searching && (
        <div className={styles.toolbar}>
          <Icon name="user" />
          <div className={styles.name}>{state.displayName}</div>
          <Button type="button" aria-expanded={profile} onClick={() => setProfile(!profile)}>
            Edit name
            <Icon name="name" size={13} />
          </Button>
          {copyButton}
          <Button type="button" aria-expanded={adding} onClick={() => setAdding(!adding)}>
            Add a friend
            <Icon name="add" size={13} />
          </Button>
        </div>
      )}
      {(searching ? rows.name : profile) && (
        <Card field="name" onVisit={() => setProfile(true)}>
          <Input
            className={styles.input}
            aria-label="Your display name"
            placeholder="Name shown to friends"
            disabled={busy}
            value={name ?? state.displayName}
            onValueChange={setName}
            onKeyDown={(e) => {
              if (e.key === 'Enter') saveName()
            }}
          />
          <Button type="button" disabled={busy} onClick={saveName}>
            Save
          </Button>
        </Card>
      )}
      {searching && rows.code && <Card field="code" />}
      {(searching ? rows.add : adding) && (
        <Card field="add" onVisit={() => setAdding(true)}>
          {!searching && (
            <>
              <Input
                className={styles.input}
                aria-label="Friend code"
                placeholder="gfr-…"
                disabled={busy}
                value={code}
                onValueChange={setCode}
                onKeyDown={(e) => {
                  if (e.key === 'Enter') send()
                }}
              />
              <Button type="button" disabled={busy} onClick={send}>
                Send request
              </Button>
            </>
          )}
        </Card>
      )}
      {rows.requests &&
        (searching || state.incomingRequests.length + state.outgoingRequests.length > 0) && (
          <section className={styles.card}>
            <h2 className={styles.title}>Requests</h2>
            {contacts.incoming.map(({ nodeId, name }) => (
              <div key={'in' + nodeId} className={styles.row}>
                <div className={styles.name}>
                  <SettingTitle target={'request/' + nodeId}>
                    {requestTitle({ name, nodeId })}
                  </SettingTitle>
                  <div className={styles.hint}>wants to add you as a friend</div>
                </div>
                <Button
                  type="button"
                  disabled={busy}
                  onClick={() => void run({ type: 'respondFriendRequest', nodeId, accept: true })}
                >
                  Accept
                </Button>
                <Button
                  type="button"
                  disabled={busy}
                  onClick={() => void run({ type: 'respondFriendRequest', nodeId, accept: false })}
                >
                  Decline
                </Button>
              </div>
            ))}
            {contacts.outgoing.map(({ nodeId, name }) => (
              <div key={'out' + nodeId} className={styles.row}>
                <div className={styles.name}>{requestTitle({ name, nodeId })} · pending</div>
                <Button
                  type="button"
                  disabled={busy}
                  onClick={() => void run({ type: 'withdrawFriendRequest', nodeId })}
                >
                  Withdraw
                </Button>
              </div>
            ))}
          </section>
        )}
      {pairing.requests}
      {rows.list && (
        <section className={styles.card}>
          <h2 className={styles.title}>Friends · {state.friends.length}</h2>
          {!state.friends.length && (
            <div className={styles.hint}>No friends yet — share your code to get started.</div>
          )}
          {contacts.friends.map((friend) => {
            const nodeId = friend.nodeId
            if (editing?.id === nodeId) {
              const save = () =>
                void run(
                  { type: 'setFriendNickname', nodeId, nickname: editing.value.trim() || null },
                  () => setEditing(undefined),
                )
              return (
                <div key={nodeId} className={styles.row}>
                  <Input
                    autoFocus
                    className={styles.input}
                    aria-label="Nickname"
                    disabled={busy}
                    placeholder="Only you see this name"
                    value={editing.value}
                    onValueChange={(value) => setEditing({ id: nodeId, value })}
                    onKeyDown={(event) => {
                      if (event.key === 'Enter') save()
                      if (event.key === 'Escape') {
                        event.preventDefault()
                        event.stopPropagation()
                        setEditing(undefined)
                      }
                    }}
                  />
                  <Button type="button" disabled={busy} onClick={save}>
                    Save
                  </Button>
                  <Button type="button" disabled={busy} onClick={() => setEditing(undefined)}>
                    Cancel
                  </Button>
                </div>
              )
            }
            return (
              <Fragment key={nodeId}>
                <div className={styles.row}>
                  <span className={styles.dot} data-online={friend.online ? 'true' : 'false'} />
                  <div className={styles.name}>
                    <SettingTitle target={'friend/' + nodeId}>
                      {friend.nickname || friend.name}
                    </SettingTitle>
                    <div className={styles.hint}>{friendStatus(friend, Date.now())}</div>
                  </div>
                  {local && (
                    <button
                      type="button"
                      className={styles.send}
                      disabled={busy}
                      onClick={() => void pick(friend)}
                    >
                      Send file or folder…
                    </button>
                  )}
                  <Menu.Root>
                    <Menu.Trigger
                      className={styles.button}
                      disabled={busy}
                      aria-label="Friend actions"
                    >
                      <svg
                        viewBox="0 0 24 24"
                        width="16"
                        height="16"
                        fill="currentColor"
                        aria-hidden="true"
                      >
                        <circle cx="5" cy="12" r="2" />
                        <circle cx="12" cy="12" r="2" />
                        <circle cx="19" cy="12" r="2" />
                      </svg>
                    </Menu.Trigger>
                    <Menu.Popup className={menu.menu}>
                      <Menu.Item
                        className={menu.menuItem}
                        onClick={() => setEditing({ id: nodeId, value: friend.nickname ?? '' })}
                      >
                        Nickname
                      </Menu.Item>
                      <Menu.Item
                        className={menu.menuItem}
                        onClick={() =>
                          setSharing((current) => (current === nodeId ? undefined : nodeId))
                        }
                      >
                        Sharing…
                      </Menu.Item>
                      <Menu.Item className={menu.menuItem} onClick={() => setRemove(friend)}>
                        Remove
                      </Menu.Item>
                    </Menu.Popup>
                  </Menu.Root>
                </div>
                {sharing === nodeId && (
                  <FriendSharingPanel
                    projects={projects}
                    state={state}
                    client={client}
                    nodeId={nodeId}
                    busy={busy}
                    run={(command) => {
                      if (latest.current === state && sameFriend(latest.current.friends, friend))
                        void run(command)
                    }}
                  />
                )}
              </Fragment>
            )
          })}
        </section>
      )}
      {offer && local && (
        <FriendFileDialog
          offer={offer}
          close={() => setOffer(undefined)}
          send={(command) => {
            if (sameFriend(latest.current.friends, offer.friend)) void run(command)
          }}
        />
      )}
      {rows.transfers && (searching || state.transfers.length > 0) && (
        <section className={styles.card}>
          <h2 className={styles.title}>Transfers</h2>
          {contacts.transfers.map((t) => {
            const peer = state.friends.find((f) => f.nodeId === t.peerId)
            const path = revealTransfer(t, local)
            const incoming = t.direction === 'incoming'
            return (
              <div key={t.id} className={styles.row}>
                <svg
                  width="13"
                  height="13"
                  role="img"
                  aria-label={incoming ? 'Incoming' : 'Outgoing'}
                  viewBox="0 0 24 24"
                  fill="none"
                  stroke="currentColor"
                  strokeWidth="2"
                  strokeLinecap="round"
                  strokeLinejoin="round"
                >
                  <path d={incoming ? 'M12 5v14m-7-7 7 7 7-7' : 'M12 19V5m-7 7 7-7 7 7'} />
                </svg>
                <div className={styles.name}>
                  <div className={styles.transferTitle}>{t.title}</div>
                  <div className={styles.meta}>
                    {peer?.nickname || peer?.name || t.peerName} · {transferStatus(t)}
                  </div>
                </div>
                {t.sessionId && (
                  <Button
                    type="button"
                    onClick={async () => {
                      if (!(await openChat(t.sessionId!).catch(() => false)))
                        setError('Could not open the chat.')
                    }}
                  >
                    Open chat
                  </Button>
                )}
                {path && (
                  <Button
                    type="button"
                    onClick={() => {
                      try {
                        revealWorkspacePath(path)
                      } catch {
                        setError('Could not reveal the folder.')
                      }
                    }}
                  >
                    Show in Finder
                  </Button>
                )}
                {activeTransfer(t) && (
                  <Button
                    type="button"
                    disabled={busy}
                    onClick={() => void run({ type: 'cancelTransfer', transferId: t.id })}
                  >
                    Cancel
                  </Button>
                )}
              </div>
            )
          })}
        </section>
      )}
      {pairing.devices}
      {remove && (
        <AlertDialog.Root
          open
          onOpenChange={(open) => {
            if (!open) setRemove(undefined)
          }}
        >
          <AlertDialog.Viewport>
            <AlertDialog.Backdrop />
            <AlertDialog.Popup className={dialog.dialog}>
              <div className={dialog.header}>
                <AlertDialog.Title className={dialog.title}>
                  Remove {remove.nickname || remove.name}?
                </AlertDialog.Title>
                <AlertDialog.Description className={dialog.description}>
                  They leave your friends list — pairing again is the way back.
                </AlertDialog.Description>
              </div>
              <div className={dialog.buttons}>
                <button
                  type="button"
                  autoFocus
                  className={dialog.row}
                  onClick={() => setRemove(undefined)}
                >
                  Cancel
                </button>
                <button
                  type="button"
                  className={dialog.row}
                  onClick={() => {
                    setRemove(undefined)
                    if (sameFriend(state.friends, remove))
                      void run({ type: 'removeFriend', nodeId: remove.nodeId })
                  }}
                >
                  Remove
                </button>
              </div>
            </AlertDialog.Popup>
          </AlertDialog.Viewport>
        </AlertDialog.Root>
      )}
    </div>
  )
}
