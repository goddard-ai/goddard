import { terminalCloseTarget } from './terminal-dock-shortcuts'
import { useTerminalHeaderKeys } from './use-terminal-header-keys'
import { terminalEscapeGroup } from '../terminal/escape'
import { confirmedClosingPanes } from './terminal-sidebar'
import { SurfaceStrip } from './surface-chooser'
import { DesktopSidePanelLayout, TerminalPanelResize } from './desktop-side-panel'
import dockStyles from './remote-terminal-dock.style'
import { TerminalCloseDialog } from './terminal-close-dialog'
import { subscribe, useSnapshot } from 'onyxia/valtio'
import { useContext, useEffect, useLayoutEffect, useRef, useState } from 'react'
import { forgetRemoteDock, rememberRemoteDock, type RemoteTerminalLocation } from './remote-terminal-move'
import type { useRemoteGit } from './remote-git-panel'
import type { RemoteWorkspace } from './remote-workspace-mount'
import { remoteSplitLimit, type RemoteDock, type RemoteTerminalCommand } from './remote-terminals'
import type { TerminalActions } from './terminal-checkout'
import { isWorkspaceShortcut, type WorkspaceShortcut } from './terminal-shortcuts'
import { TerminalView } from './terminal-view.macos'
import { TerminalToggle } from './terminal-toggle'
import { TerminalCardHeader } from './terminal-card-header'
import { TerminalPaneMenu } from './terminal-pane-menu'
import { activateRemoteCloseRecovery, finishRemoteTerminalClose } from './remote-terminal-close'
import { createTerminalCloseQueue } from './terminal-close-queue'
import { terminalHistory } from './terminal-history.macos'
import { paneFrames, paneGroup, paneIds, removePane, taskPaneLimit } from './terminal-panes'
import { applyTerminalShellEvent, terminalCancelFocus, terminalCloseReason } from './terminal-shell-state'
import styles from './desktop-home.style'

export type RemoteTerminalProps = {
  terminalFocused: React.RefObject<string>
  terminalCommand: React.RefObject<((action: RemoteTerminalCommand) => void) | null>
  cardHeight: number
  terminalActions: Map<string, TerminalActions>
  openPalette: (id: string) => void
  openFinder: () => void
  workspaceShortcut: (action: WorkspaceShortcut, terminalId: string) => void
  stopTaskFromTerminal?: () => void
}

export function RemoteTerminalToggle({
  dock,
  command,
}: {
  dock: RemoteDock
  command: RemoteTerminalProps['terminalCommand']
}) {
  const { visible } = useSnapshot(dock.state)
  return <TerminalToggle open={visible} toggle={() => command.current?.('toggle')} />
}

const restoredDocks = new WeakSet<RemoteDock>()
const privateDocks = new WeakSet<RemoteDock>()

export function isPrivateRemoteDock(dock: RemoteDock) {
  return privateDocks.has(dock)
}

export function PersistedRemoteTerminalDock({
  workspace,
  identity,
  hostId,
  dock,
  git,
  recoverSavedTerminals,
  ...props
}: RemoteTerminalProps & {
  workspace: RemoteWorkspace
  identity: object
  hostId: string
  dock: RemoteDock
  recoverSavedTerminals?: (location: RemoteTerminalLocation) => void
  git: NonNullable<ReturnType<typeof useRemoteGit>>
  focusComposer: () => void
}) {
  const [ready, setReady] = useState(false)
  const [closeState, setCloseState] = useState<{
    queue: ReturnType<typeof createTerminalCloseQueue>
    scope: string
  } | null>(null)
  useEffect(() => {
    let cancelled = false
    let unsubscribe: (() => void) | undefined
    let queue: ReturnType<typeof createTerminalCloseQueue> | undefined
    let retry: ReturnType<typeof setTimeout> | undefined
    setReady(false)
    setCloseState(null)
    function scheduleRetry() {
      if (cancelled || !git.current() || retry !== undefined) return
      retry = setTimeout(() => {
        retry = undefined
        void setup()
      }, 5000)
    }
    async function setup() {
      if (git.task.incognito) privateDocks.add(dock)
      if (privateDocks.has(dock)) {
        forgetRemoteDock(identity, git.task.id)
        if (!cancelled && git.current()) setReady(true)
        return
      }
      try {
        const transport = await workspace.remotes.terminalScopeFor(hostId, identity)
        if (cancelled || !git.current()) return
        if (!transport) {
          setReady(true)
          scheduleRetry()
          return
        }
        const scope = JSON.stringify([transport, git.task.id, git.target.cwd])
        queue = createTerminalCloseQueue()
        queue.restore(localStorage, scope)
        if (!queue.isDurable()) throw new Error('Terminal close recovery is unavailable.')
        if (!restoredDocks.has(dock)) {
          dock.restoreLayout(localStorage, scope, queue.isPending, true)
          restoredDocks.add(dock)
        } else {
          for (const pane of [...dock.state.panes]) {
            if (queue.isPending(pane.id) && pane.closing) dock.disposed(pane.id, true)
          }
        }
        unsubscribe = subscribe(
          dock.state,
          () => {
            if (!git.current()) return
            try {
              dock.saveLayout(localStorage, scope)
            } catch {}
          },
          true,
        )
        activateRemoteCloseRecovery(
          () => dock.saveLayout(localStorage, scope),
          () => queue!.setClient(git.client),
        )
        rememberRemoteDock({
          identity,
          client: git.client,
          host: { hostId, transport },
          task: git.task.id,
          cwd: git.target.cwd,
        })
        setCloseState({ queue, scope })
        setReady(true)
      } catch {
        unsubscribe?.()
        unsubscribe = undefined
        queue?.dispose()
        queue = undefined
        if (!cancelled && git.current()) {
          setReady(true)
          scheduleRetry()
        }
      }
    }
    void setup()
    return () => {
      cancelled = true
      if (retry !== undefined) clearTimeout(retry)
      unsubscribe?.()
      queue?.dispose()
    }
  }, [
    workspace,
    identity,
    hostId,
    dock,
    git.client,
    git.task.id,
    git.task.incognito,
    git.target.cwd,
    git.target.projectPath,
    git.target.linked,
    git.target.base,
  ])
  const recovered = useRef<RemoteDock | undefined>(undefined)
  useEffect(() => {
    if (!ready || !closeState || !recoverSavedTerminals || recovered.current === dock ||
        privateDocks.has(dock) || git.task.incognito || git.task.boss_managed || !git.current()) return
    const transport = workspace.remotes.knownTerminalScope(hostId, identity)
    if (!transport || closeState.scope !== JSON.stringify([transport, git.task.id, git.target.cwd])) return
    // Let the desktop finish saving its current layout before appending old tabs.
    const timer = setTimeout(() => {
      if (!git.current()) return
      recovered.current = dock
      recoverSavedTerminals({
        identity, client: git.client, host: { hostId, transport }, task: git.task.id, cwd: git.target.cwd,
      })
    }, 0)
    return () => clearTimeout(timer)
  }, [ready, closeState, recoverSavedTerminals, dock, git, workspace, hostId, identity])
  return ready ? (
    <RemoteTerminalDock dock={dock} git={git} closeState={closeState} {...props} />
  ) : null
}

export function RemoteTerminalDock({
  dock,
  git,
  terminalCommand,
  terminalFocused: focused,
  cardHeight,
  terminalActions,
  openPalette,
  openFinder,
  workspaceShortcut,
  stopTaskFromTerminal,
  focusComposer,
  closeState,
}: RemoteTerminalProps & {
  dock: RemoteDock
  git: NonNullable<ReturnType<typeof useRemoteGit>>
  focusComposer: () => void
  closeState?: { queue: ReturnType<typeof createTerminalCloseQueue>; scope: string } | null
}) {
  const { state } = dock
  const { panes, visible, selected, zoom, focus, groups } = useSnapshot(state)
  const layout = useContext(DesktopSidePanelLayout)
  const group = paneGroup([...groups], selected)
  const ids = paneIds(group)
  const large = ids.length > taskPaneLimit
  const expanded = large || !!zoom
  const side = layout?.remoteTerminalSide && !expanded
  const restoring = !closeState && !privateDocks.has(dock) && !restoredDocks.has(dock)
  const activeTab = layout?.activeRemoteTerminal
  // The tab can mount before the PTY roster. Retry on arrival without refocusing
  // on each subsequent title, shell, or output update.
  const restoredTab = activeTab && panes.some(pane => pane.id === activeTab) ? activeTab : null
  const syncTabs = layout?.remoteTerminalSide ? layout.syncRemoteTabs : undefined
  function reportTabs(reveal = false) {
    if (!syncTabs) return
    syncTabs(dock.panelTabs(), state.visible ? state.selected : null, reveal, restoring)
  }
  const previousPanel = useRef<{ dock: RemoteDock; tab: string | null; large: boolean } | null>(null)
  useLayoutEffect(() => {
    const previous = previousPanel.current?.dock === dock ? previousPanel.current : null
    const revealCommand = dock.reconcilePanel(previous?.tab === restoredTab ? null : restoredTab)
    // Closing a fourth pane or moving one out returns the surviving split to the strip.
    reportTabs(revealCommand || (!!previous?.large && visible && !large))
    previousPanel.current = { dock, tab: restoredTab, large: visible && large }
  }, [syncTabs, dock, panes, groups, selected, visible, large, restoring, restoredTab])
  const reportSurface = layout?.setRemoteDockSurface
  useLayoutEffect(() => {
    reportSurface?.(visible ? side ? 'side' : 'floating' : null)
    return () => reportSurface?.(null)
  }, [reportSurface, visible, side])
  const [closing, setClosing] = useState<string[] | null>(null)
  const [armed, setArmed] = useState({ id: '', deadline: 0 })
  const terminalHeaderKeys = useTerminalHeaderKeys()
  const dockEscape = terminalEscapeGroup(panes, ids, armed)
  const frames = paneFrames(zoom || group)
  const split = frames.size > 1
  function hide() {
    if (side && layout?.showSideTerminal) layout.hideSideTerminal()
    state.visible = false
    focused.current = ''
    setArmed({ id: '', deadline: 0 })
    focusComposer()
  }
  useEffect(
    () => () => {
      focused.current = ''
    },
    [focused],
  )
  function expand(id: string) {
    state.selected = id
    state.zoom = state.zoom === id ? '' : id
    state.focus++
  }
  function command(action: RemoteTerminalCommand) {
    if (!git.current() || closing) return
    if (typeof action === 'object') {
      if (!state.panes.some(item => item.id === action.id && !item.closing)) return
      if (action.type === 'select') dock.restoreTab(action.id)
      else requestPaneClose(action.type === 'closeGroup'
        ? paneIds(paneGroup(state.groups, action.id))
        : [action.id])
    } else if (action === 'hide') hide()
    else if (action === 'new') dock.newTerminal(focused.current)
    else if (action === 'split' || action === 'split-down' || action === 'maximize') {
      const pane = [focused.current, zoom, selected].find((id) => id && frames.has(id))
      if (visible && pane) {
        if (action === 'maximize') expand(pane)
        else dock.open(pane, action === 'split-down')
      }
    } else if (action === 'cycle') {
      if (dock.cycle()) hide()
    } else if (!state.selected) dock.open()
    else if (state.visible && focused.current) hide()
    else {
      state.visible = true
      state.focus++
    }
    if (typeof action === 'string' && state.visible) reportTabs(true)
  }
  useEffect(() => {
    terminalCommand.current = command
    return () => {
      terminalCommand.current = null
    }
  })
  useEffect(() => {
    if (!armed.id) return
    if (!dockEscape.deadline || !visible || (side && !layout?.showSideTerminal)) {
      setArmed({ id: '', deadline: 0 })
      return
    }
    const timer = setTimeout(
      () => setArmed({ id: '', deadline: 0 }),
      Math.max(0, armed.deadline - Date.now()),
    )
    return () => clearTimeout(timer)
  }, [armed, dockEscape.deadline, visible, side, layout?.showSideTerminal])
  const target = panes.find((item) => item.id === closing?.[0])
  useEffect(() => {
    if (closing && !target) setClosing(null)
  }, [closing, target])
  function requestPaneClose(ids: string[], confirmed = false) {
    if (!git.current()) return
    const targets = confirmedClosingPanes(state.panes, state.groups, ids)
    if (!targets) {
      const remaining = state.panes.find(pane => ids.includes(pane.id))
      if (remaining) remaining.error = 'The terminal group changed. Review it before closing.'
      return
    }
    if (!confirmed && terminalCloseReason(targets, git.client.connected)) {
      setClosing(ids)
      return
    }
    for (const pane of targets) {
      if (closeState) {
        try {
          terminalHistory(closeState.scope, pane.scrollbackId ?? pane.id).remove()
        } catch {
          pane.error = 'Could not remove terminal history.'
          continue
        }
      }
      if (pane.exited) {
        dock.close(pane.id)
        continue
      }
      if (closeState && !closeState.queue.stage(pane.id)) {
        pane.error = 'Could not save terminal closure.'
        continue
      }
      // Let TerminalView finish any in-flight open before sending close.
      pane.closing = true
    }
    if (visible && (!side || layout?.showSideTerminal) && ids.includes(selected) &&
        !state.panes.some(item => !item.closing)) focusComposer()
  }
  return (
    <>
      <div
        className={
          !visible || (side && !layout?.showSideTerminal) ? styles.hiddenTerminalSurface
            : side ? styles.sideTerminal : expanded ? dockStyles.expanded : styles.paneDock
        }
        data-panel-width={side || undefined}
        style={side ? { width: layout?.terminalWidth } : split && !expanded ? { height: cardHeight } : undefined}
      >
        {side && <SurfaceStrip />}
        <div className={side || split || zoom ? styles.paneGroup : styles.paneDock} style={split && !side && !expanded ? { height: cardHeight } : undefined}>
        {panes.map((item, index) => {
          const { id } = item
          const pane = state.panes[index]!
          if (item.closing) return null
          const active = visible && frames.has(id) && (!side || !!layout?.showSideTerminal)
          function exited() {
            pane.exited = true
            pane.shell.running = false
            pane.error = 'Terminal process exited.'
          }
          function requestClose() {
            requestPaneClose([id])
          }
          return (
            <section
              key={id}
              aria-label="Terminal"
              className={
                !active
                  ? styles.hiddenTerminalSurface
                  : split
                    ? styles.splitPane
                    : side ? styles.paneGroup : styles.terminalPanel
              }
              style={split ? frames.get(id) : side ? undefined : { height: zoom ? 'calc(100% - 12px)' : cardHeight }}
            >
              <header
                className={styles.terminalCardHeader}
                onKeyDown={(event) => {
                  if (!active || closing || !git.current()) return
                  const action = terminalHeaderKeys.current?.(event, id, !side)
                  if (!action) return
                  if (action === 'close-docked') return requestClose()
                  if (!dockEscape.busy || dockEscape.deadline > Date.now())
                    hide()
                  else setArmed({ id, deadline: Date.now() + 3000 })
                }}
              >
                {active && (
                  <TerminalCardHeader
                    title={item.title}
                    client={git.client}
                    cwd={item.shell.workingDirectory}
                    projects={git.projects}
                    armed={!!dockEscape.deadline}
                    expand={() => expand(id)}
                    dismiss={hide}
                    actions={
                      <TerminalPaneMenu
                        grouped={ids.length > 1}
                        full={ids.length >= remoteSplitLimit(zoom === id, ids.length)}
                        maximized={zoom === id}
                        standalone={false}
                        split={(down) => dock.open(id, down)}
                        toggle={() => expand(id)}
                        moveOut={() => {
                          state.groups = removePane(state.groups, id)
                          dock.select(id)
                        }}
                        unsplit={() => {
                          state.groups = state.groups.filter((tree) => !paneIds(tree).includes(id))
                          dock.select(id)
                        }}
                      />
                    }
                  />
                )}
              </header>
              {item.error && (
                <div role="status" className="error-message">
                  {item.error}
                </div>
              )}
              <div className={styles.terminalCardBody}>
                <TerminalView
                  client={git.client}
                  id={id}
                  commandReviews={dock.commandReviews}
                  owner={git.task.id}
                  remote
                  commandTask={() => git.task}
                  command={pane.command}
                  commandTerminal={pane.commandTerminal}
                  cwd={item.cwd}
                  restoreRoot={git.target.cwd}
                  historyScope={closeState?.scope ?? null}
                  historyAllowed={() => git.current() && !git.task.incognito}
                  historyId={item.scrollbackId ?? id}
                  shell={item.shell}
                  resume={item.started}
                  retain={() => !pane.closing}
                  onStarted={() => {
                    pane.started = true
                  }}
                  focusPane={selected === id}
                  active={active}
                  docked={active}
                  floating={active && !side}
                  groupBusy={active && dockEscape.busy}
                  escapeDeadline={active ? dockEscape.deadline : 0}
                  terminalActions={terminalActions}
                  workspaceFollowers={dock.followers}
                  focusRequest={focus}
                  onFocusChange={(value) => {
                    if (value && active) {
                      focused.current = id
                      state.selected = id
                    } else if (focused.current === id) focused.current = ''
                  }}
                  onEscape={(action, deadline) => {
                    if (!active) return
                    if (action === 'hide') hide()
                    else if (action === 'arm' && deadline) setArmed({ id, deadline })
                    else if (action === 'clear') setArmed(current =>
                      current.deadline === deadline && ids.includes(current.id)
                        ? { id: '', deadline: 0 } : current,
                    )
                  }}
                  onTitle={(title) => {
                    pane.title = pane.customTitle || title.trim() || 'Terminal'
                  }}
                  onShellEvent={(event) => {
                    pane.shell = applyTerminalShellEvent(pane.shell, event)
                  }}
                  commandClaim={dock.commandClaim(id)}
                  commandPreview={dock.commandPreview(id)}
                  previewVisible={layout?.remoteCommandId === id}
                  onCommandFinished={code => {
                    if (!git.current()) return false
                    const result = dock.finishCommand(id, code)
                    if (!result) return
                    layout?.remoteCommandFinished(id, result.command, code, result.preview)
                    if (result.reveal) reportTabs(true)
                    if (result.close) requestPaneClose([id], true)
                  }}
                  onExit={exited}
                  onMissing={(directory) => {
                    if (!git.current() || closing?.includes(id) || !git.client.connected) return
                    if (!dock.restore(id, directory, git.task, git.projects)) exited()
                  }}
                  onRecovered={(message) => {
                    if (pane.error === message) pane.error = null
                  }}
                  onError={(error) => {
                    pane.error = error
                  }}
                  onDisposed={(closed) => {
                    if (closeState && pane.closing) {
                      dock.disposed(id, true)
                      if (!git.current()) return
                      finishRemoteTerminalClose(id, closed, closeState.queue, () =>
                        dock.saveLayout(localStorage, closeState.scope),
                      )
                    } else dock.disposed(id, closed)
                  }}
                  onShortcut={(shortcut) => {
                    if (!active || !git.current() || closing) return
                    if (isWorkspaceShortcut(shortcut)) return workspaceShortcut(shortcut, id)
                    if (shortcut === 'close' || shortcut === 'close-docked') {
                      const target = terminalCloseTarget(shortcut, !side)
                      if (target === 'pane') requestClose()
                      else if (target === 'group') command({ type: 'closeGroup', id })
                      return
                    }
                    if (shortcut === 'stop-task') stopTaskFromTerminal?.()
                    else if (shortcut === 'new') {
                      dock.newTerminal(id)
                      reportTabs(true)
                    } else if (shortcut === 'split' || shortcut === 'split-down')
                      dock.open(id, shortcut === 'split-down')
                    else if (shortcut === 'maximize') expand(id)
                    else if (shortcut === 'finder') openFinder()
                    else if (shortcut === 'palette') openPalette(id)
                    else if (shortcut === 'cycle') {
                      if (dock.cycle()) hide()
                      else reportTabs(true)
                    } else hide()
                  }}
                />
              </div>
            </section>
          )
        })}
        </div>
        {side && <TerminalPanelResize />}
      </div>
      <TerminalCloseDialog
        targets={target ? closing : null}
        title={target?.title}
        running={panes.some(item => closing?.includes(item.id) && item.shell.running)}
        cancel={() => {
          setClosing(null)
          const pane = terminalCancelFocus(closing, selected, (id) => frames.has(id))
          if (pane && visible && (!side || layout?.showSideTerminal)) {
            state.selected = pane
            state.focus++
          } else focusComposer()
        }}
        confirm={() => {
          setClosing(null)
          if (closing) requestPaneClose(closing, true)
        }}
      />
    </>
  )
}
