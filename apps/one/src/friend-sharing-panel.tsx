import type { Command, FriendsState, SyncLinkInfo, WakuClient } from '@waku/client'
import { Fragment, useEffect, useMemo, useState } from 'react'
import { AlertDialog } from 'one/ui'
import { createButton } from 'onyxia/pandacss'
import { SharedSessions } from './friend-watch-view'
import { sharingRows, syncChange, type ShareProject } from './friend-sharing'
import styles from './friend-sharing-panel.style'
import controls from './friend-settings-page.style'
import switches from './daemon-settings-page.style'
import dialog from './archive-dialog.style'

const Button = createButton(() => controls.button)
type Actions = { busy: boolean; run(command: Command): void }
function Toggle({
  label,
  enabled,
  busy,
  toggle,
}: {
  label: string
  enabled: boolean
  busy: boolean
  toggle(): void
}) {
  return (
    <button
      type="button"
      role="switch"
      aria-label={label}
      aria-checked={enabled}
      disabled={busy}
      onClick={toggle}
      className={enabled ? switches.on : switches.off}
    >
      <span className={switches.thumb} />
    </button>
  )
}

function StopSharing({
  title,
  detail,
  action,
  busy,
  confirm,
  project = false,
}: {
  title: string
  detail: string
  action: string
  busy: boolean
  confirm(): void
  project?: boolean
}) {
  const [open, setOpen] = useState(false)
  return (
    <>
      {project ? (
        <Toggle label={title} enabled busy={busy} toggle={() => setOpen(true)} />
      ) : (
        <Button type="button" disabled={busy} onClick={() => setOpen(true)}>
          {action}
        </Button>
      )}
      {open && (
        <AlertDialog.Root open onOpenChange={setOpen}>
          <AlertDialog.Viewport>
            <AlertDialog.Backdrop />
            <AlertDialog.Popup className={dialog.dialog}>
              <div className={dialog.header}>
                <AlertDialog.Title className={dialog.title}>{title}</AlertDialog.Title>
                <AlertDialog.Description className={dialog.description}>
                  {detail}
                </AlertDialog.Description>
              </div>
              <div className={dialog.buttons}>
                <button
                  type="button"
                  autoFocus
                  className={dialog.row}
                  onClick={() => setOpen(false)}
                >
                  Cancel
                </button>
                <button
                  type="button"
                  className={dialog.row}
                  disabled={busy}
                  onClick={() => {
                    setOpen(false)
                    confirm()
                  }}
                >
                  {action}
                </button>
              </div>
            </AlertDialog.Popup>
          </AlertDialog.Viewport>
        </AlertDialog.Root>
      )}
    </>
  )
}

export function FriendSharingPanel({
  projects,
  state,
  nodeId,
  client,
  busy,
  run,
}: Actions & {
  projects: readonly ShareProject[]
  state: FriendsState
  nodeId: string
  client: WakuClient
}) {
  const rows = useMemo(() => sharingRows(projects, state, nodeId), [projects, state, nodeId])
  return (
    <div className={styles.panel}>
      <h3 className={styles.heading}>Shared with them</h3>
      {rows.local.map(({ project, label, share }) => (
        <Fragment key={project.id}>
          <div className={styles.row}>
            <span className={styles.label}>{label}</span>
            {share ? (
              <StopSharing
                project
                key={JSON.stringify([project.path, share.originUrl, share.sharedAtMs])}
                title={`Stop sharing ${label}?`}
                detail="The friend loses access to this project — its sync links and shared sessions stop."
                action="Unshare"
                busy={busy}
                confirm={() =>
                  run({ type: 'unshareProjectWithFriend', nodeId, originUrl: share.originUrl })
                }
              />
            ) : (
              <Toggle
                label={'Share ' + label}
                enabled={false}
                busy={busy}
                toggle={() =>
                  run({ type: 'shareProjectWithFriend', nodeId, projectPath: project.path })
                }
              />
            )}
          </div>
          {share && (
            <div className={styles.sessions}>
              <span className={styles.label}>Share sessions</span>
              <Toggle
                label={'Share sessions for ' + label}
                enabled={share.shareSessions}
                busy={busy}
                toggle={() =>
                  run({
                    type: 'setFriendSessionSharing',
                    nodeId,
                    originUrl: share.originUrl,
                    enabled: !share.shareSessions,
                  })
                }
              />
            </div>
          )}
        </Fragment>
      ))}
      {!rows.local.length && (
        <div className={styles.hint}>Add a project to share it with friends.</div>
      )}
      {!!rows.incoming.length && <h3 className={styles.heading}>Shared with you</h3>}
      {rows.incoming.map((share) => (
        <Fragment key={JSON.stringify([share.peerId, share.originUrl, share.receivedAtMs])}>
          <div className={styles.row}>
            <div className={styles.label}>
              {share.projectName}
              <div className={styles.hint}>
                {share.matchedProjectName
                  ? 'matches ' + share.matchedProjectName
                  : 'no local checkout'}
              </div>
            </div>
            {share.matchedPath && !share.syncEnabled && (
              <Button
                type="button"
                disabled={busy}
                onClick={() =>
                  run({ type: 'enableFriendSync', nodeId, originUrl: share.originUrl })
                }
              >
                Enable sync
              </Button>
            )}
          </div>
          {share.shareSessions && (
            <SharedSessions
              client={client}
              share={share}
              peerName={
                state.friends.find((friend) => friend.nodeId === nodeId)?.nickname || share.peerName
              }
            />
          )}
        </Fragment>
      ))}
      {rows.links.map((link) => (
        <SyncLink
          key={JSON.stringify([link.id, link.createdAtMs, link.repoPath])}
          link={link}
          client={client}
          busy={busy}
          run={run}
        />
      ))}
    </div>
  )
}

function SyncLink({
  link,
  client,
  run,
  busy,
}: Actions & { link: SyncLinkInfo; client: WakuClient }) {
  const [listing, setListing] = useState<{ branches: string[]; defaultBranch: string | null }>()
  useEffect(() => {
    let active = true
    void client
      .request({ type: 'getFriendSyncBranches', linkId: link.id })
      .then((reply) => {
        if (active && reply.type === 'friendSyncBranches' && reply.linkId === link.id)
          setListing(reply)
      })
      .catch(() => {
        /* Enabled branches remain available on lookup failure. */
      })
    return () => {
      active = false
    }
  }, [client, link.id])
  const enabledSet = new Set(link.enabledBranches)
  const pausedSet = new Set(link.pausedBranches)
  const name = link.repoPath.split('/').filter(Boolean).at(-1) || link.repoPath
  return (
    <>
      <div className={styles.link}>
        <span className={styles.label}>
          Syncing {name} with {link.peerName}
        </span>
        {!link.peerSyncEnabled && <span className={styles.warning}>waiting for friend</span>}
      </div>
      <div className={styles.row}>
        <div className={styles.label}>
          Auto-push commits
          <div className={styles.hint}>
            Commits you land on synced branches push to origin automatically.
          </div>
        </div>
        <Toggle
          label={'Auto-push commits for ' + name}
          enabled={link.autoPush}
          busy={busy}
          toggle={() => run(syncChange(link))}
        />
      </div>
      <h3 className={styles.heading}>Branches</h3>
      {(listing?.branches ?? link.enabledBranches).map((branch) => {
        const enabled = enabledSet.has(branch)
        const change = () => run(syncChange(link, branch))
        return (
          <div className={styles.row} key={branch}>
            <span className={styles.label}>
              {branch}
              {listing?.defaultBranch === branch ? ' · default' : ''}
            </span>
            {enabled && pausedSet.has(branch) ? (
              <>
                <span className={styles.warning}>paused — sync again to resume</span>
                <Button type="button" disabled={busy} onClick={change}>
                  Sync now
                </Button>
              </>
            ) : (
              <Toggle label={'Sync ' + branch} enabled={enabled} busy={busy} toggle={change} />
            )}
          </div>
        )
      })}
      <div className={styles.end}>
        <StopSharing
          title={`Disable sync for ${name} with ${link.peerName}?`}
          detail="The link is torn down on both sides — branches stop updating until it's set up again."
          busy={busy}
          action="Disable sync"
          confirm={() => run({ type: 'disableFriendSync', linkId: link.id })}
        />
      </div>
    </>
  )
}
