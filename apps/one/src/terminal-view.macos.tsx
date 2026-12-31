import type { CommandClaim } from './terminal-title'
import { isFontAction } from './desktop-font'
import type { DesktopTerminal } from './terminal-layout'
import { recordOperation } from './action-journal'
import { terminalLinkTarget } from '../terminal/links'
import { terminalPreferences } from './terminal-settings'
import { revealWorkspacePath } from './workspace-tree-actions.macos'
import { terminalMenu } from './terminal-menu'
import { TerminalMenuPopup } from './terminal-menu-popup'
import { createTerminalCommand, recoverTerminalCommand, type TerminalCommandReviews } from './terminal-command'
import { TerminalCommandBar } from './terminal-command-bar'
import commandStyles from './terminal-command-bar.style'
import { terminalGridBindings } from './terminal-find-shortcuts'
import { AvailableShortcuts, desktopShortcutProfile, desktopTerminalShortcuts } from './desktop-shortcuts.macos'
import { localServerURL } from './terminal-localhost'
import { useSnapshot } from 'onyxia/valtio'
import { desktopTheme, useDesktopTheme } from './appearance-settings'
import { applyFontAction, desktopFonts } from './desktop-font-store'
import { One } from 'one'
import type { AgentSession, CustomCommand, WakuClient } from '@waku/client'
import { macOS } from 'one/macos'
import { Bundle, FileManager, NSURL, ProcessInfo } from 'one/macos/Foundation'
import { NSApplication, NSPasteboard, NSPasteboard_PasteboardType, type NSResponder } from 'one/macos/AppKit'
import { WKWebView, WKWebViewConfiguration } from 'one/macos/WebKit'
import { useContext, useEffect, useLayoutEffect, useRef, useState } from 'react'
import type { TerminalActions } from './terminal-checkout'
import { missingShellHandler } from './terminal-relaunch'
import { readMacLegacyScrollback } from './legacy-terminal-state.macos'
import { terminalHistory } from './terminal-history.macos'
import { createTerminalHistoryBinding } from './terminal-history-binding'
import { DesktopLanguage, type FindResult } from './desktop-language'
import { TerminalFind } from './terminal-find'
import { TerminalBridge, type TerminalBridgeShortcut } from './terminal-bridge'
import { fontFamilies } from './font-families'
import { terminalHtmlWithFont } from './terminal-font'
import type { TerminalShellEvent, TerminalShellState } from './terminal-shell-state'

/** An isolated native WebKit surface for the local terminal renderer. */
export function TerminalView({
  client,
  id,
  owner,
  commandReviews,
  commandTask,
  remote,
  localFiles = false,
  command,
  commandTerminal,
  commandClaim,
  syncCommand,
  cwd,
  active,
  focusPane,
  resume,
  shell,
  restoreRoot = cwd,
  legacyScrollbackId,
  historyScope,
  historyAllowed,
  onStarted,
  historyId,
  retain,
  docked,
  groupBusy = shell.running,
  floating = false,
  escapeDeadline,
  terminalActions,
  workspaceFollowers,
  focusRequest,
  onServer,
  onOpenServer,
  onTitle,
  onShellEvent,
  onCommandFinished,
  commandPreview, previewVisible,
  onMissing,
  onExit,
  onError,
  onRecovered,
  onShortcut,
  onFocusChange,
  onEscape,
  onDisposed,
}: {
  client: WakuClient
  id: string
  owner?: string
  commandReviews?: TerminalCommandReviews
  commandTask: () => AgentSession | null
  remote?: boolean
  localFiles?: boolean
  command?: CustomCommand
  commandTerminal?: boolean
  commandClaim?: CommandClaim
  syncCommand?: boolean
  cwd: string
  active: boolean
  focusPane: boolean
  shell: TerminalShellState
  restoreRoot?: string
  historyScope: string | null
  historyAllowed?: () => boolean
  onStarted?: () => void
  historyId: string
  legacyScrollbackId?: string
  resume: boolean
  retain: () => boolean
  docked: boolean
  groupBusy?: boolean
  floating?: boolean
  escapeDeadline: number
  terminalActions: Map<string, TerminalActions>
  workspaceFollowers?: Map<string, () => boolean>
  focusRequest: number
  onServer?: (url: string) => void
  onOpenServer?: (inTab: boolean) => void
  onTitle: (title: string) => void
  onShellEvent: (event: TerminalShellEvent) => void
  onCommandFinished?: (code: number | null) => void | false
  commandPreview?: DesktopTerminal['commandPreview']
  previewVisible?: boolean
  onMissing: (directory: string) => void
  onExit: () => void
  onError: (message: string) => void
  onRecovered?: (message: string) => void
  onShortcut: (shortcut: TerminalBridgeShortcut) => void
  onFocusChange: (focused: boolean) => void
  onEscape: (action: 'arm' | 'clear' | 'hide', deadline?: number) => void
  onDisposed: (closed: boolean) => void
}) {
  const { running } = shell
  const [view, setView] = useState<WKWebView | null>(null)
  const [rendererReady, setRendererReady] = useState(false)
  const { modifier, openInMouseMode } = useSnapshot(terminalPreferences)
  useEffect(() => {
    if (!view || !rendererReady) return
    const options = JSON.stringify({ modifier, openInMouseMode })
    void view.evaluateJavaScript('window.terminalConfigureLinks?.(' + options + ',' + localFiles + ')')
      .catch(() => callbacks.current.onError('Could not configure terminal links.'))
  }, [view, rendererReady, modifier, openInMouseMode, localFiles])
  const theme = useDesktopTheme()
  useEffect(() => {
    if (!view || !rendererReady) return
    void view.evaluateJavaScript('window.terminalSetTheme?.(' + JSON.stringify(theme) + ')')
      .catch(() => callbacks.current.onError('Could not update terminal colors.'))
  }, [view, rendererReady, theme])
  const { codeFontFamily } = useSnapshot(fontFamilies)
  const { terminalFontSize } = useSnapshot(desktopFonts)
  useEffect(() => {
    if (!view || !rendererReady) return
    void view
      .evaluateJavaScript(`window.terminalSetFont?.(${terminalFontSize}, ${JSON.stringify(codeFontFamily)})`)
      .catch(() => callbacks.current.onError('Could not resize terminal text.'))
  }, [view, rendererReady, terminalFontSize, codeFontFamily])
  const [find, setFind] = useState<{ query: string; result?: FindResult } | null>(null)
  const [findFocus, setFindFocus] = useState(0)
  const locale = useContext(DesktopLanguage)
  const availableShortcuts = useContext(AvailableShortcuts)
  const [bar, setBar] = useState<ReturnType<typeof createTerminalCommand> | null>(null)
  useLayoutEffect(() => {
    if (view && active && focusPane && !find && commandReviews?.has(id)) {
      setBar(previous => previous ?? recoverTerminalCommand(commandReviews, id, locale, () => setBar(null)))
    }
  }, [view, active, focusPane, find, commandReviews, id, locale])
  const modeWatch = useRef(0)
  const modeBar = useRef<typeof bar>(null)
  useEffect(() => {
    if (!bar || !view) return
    const watch = ++modeWatch.current
    modeBar.current = bar
    void view.evaluateJavaScript(`window.terminalWatchCommandMode(${watch})`).catch(() => {})
    return () => {
      modeBar.current = null
      void view.evaluateJavaScript('window.terminalWatchCommandMode(null)').catch(() => {})
    }
  }, [bar, view])
  const [barFocus, setBarFocus] = useState(0)
  const commandOwner = useRef({ commandTask, shell, active, locale })
  commandOwner.current = { commandTask, shell, active, locale }
  const [menu, setMenu] = useState<ReturnType<typeof terminalMenu>>(null)
  const [restoreFocusRequest, setRestoreFocusRequest] = useState(0)
  const finding = find !== null || bar !== null
  useEffect(() => {
    if (!active) {
      setBar(null)
      setMenu(null)
    }
  }, [active])
  function search(text: string, step: number) {
    if (!step) setFind((previous) => previous?.query === text ? previous : { query: text })
    void view
      ?.evaluateJavaScript('window.terminalFind?.(' + JSON.stringify(text) + ',' + step + ')')
      .catch(() => callbacks.current.onError('Could not search the terminal.'))
  }
  const currentBridge = useRef<TerminalBridge | null>(null)
  const started = useRef(resume)
  const attemptedCommand = useRef(false)
  const firstRestore = useRef(resume)
  const originalDirectory = useRef(shell.workingDirectory)
  const latestClient = useRef(client)
  latestClient.current = client
  const latestHistory = useRef({ scope: historyScope, id: historyId })
  latestHistory.current = { scope: historyScope, id: historyId }
  const retainRef = useRef(retain)
  retainRef.current = retain
  const historyBinding = useRef<ReturnType<typeof createTerminalHistoryBinding> | null>(null)
  const callbacks = useRef({
    historyAllowed,
    onStarted,
    onServer,
    onOpenServer,
    onTitle,
    onShellEvent,
    onCommandFinished,
    commandPreview, previewVisible,
    onMissing,
    onExit,
    onError,
    onRecovered,
    onShortcut,
    onFocusChange,
    onEscape,
    onDisposed,
  })
  callbacks.current = {
    historyAllowed,
    onStarted,
    onServer,
    onOpenServer,
    onTitle,
    onShellEvent,
    onCommandFinished,
    commandPreview, previewVisible,
    onMissing,
    onExit,
    onError,
    onRecovered,
    onShortcut,
    onFocusChange,
    onEscape,
    onDisposed,
  }

  useEffect(() => {
    historyBinding.current?.bind(historyScope, historyId)
    historyBinding.current?.retry()
  }, [historyScope, historyId, historyAllowed, retain])

  useEffect(() => {
    if (!view || !rendererReady || !active) return
    terminalActions.set(id, {
      restoreFocus: () => setRestoreFocusRequest(value => value + 1),
      split: (down) => callbacks.current.onShortcut(down ? 'split-down' : 'split'),
      navigate: (target) =>
        currentBridge.current?.navigate(target, () =>
          view.evaluateJavaScript('window.terminalMode()'),
        ),
      copyScrollback: () => {
        void view
          .evaluateJavaScript('window.terminalScrollback()')
          .then(async (text) => {
            if (typeof text !== 'string' || !(await One.Clipboard.setString(text)))
              throw new Error('Could not copy terminal scrollback.')
          })
          .catch((error) => callbacks.current.onError(String(error)))
      },
    })
    return () => {
      terminalActions.delete(id)
    }
  }, [view, rendererReady, active, id, terminalActions])

  useEffect(() => {
    if (!view || !rendererReady) return
    const scope = { ...availableShortcuts, server: availableShortcuts.server && !remote }
    void view.evaluateJavaScript(`window.terminalAvailableShortcuts?.(${JSON.stringify(scope)})`).catch(() => {})
  }, [view, rendererReady, availableShortcuts, remote])

  useEffect(() => {
    if (!view || !rendererReady) return
    void view
      .evaluateJavaScript(
        `window.terminalConfigureEscape?.(${docked && active}, ${running}, ${escapeDeadline}, ${!!owner && docked && active}, ${groupBusy}, ${floating})`,
      )
      .catch(() => {})
  }, [view, rendererReady, docked, active, running, escapeDeadline, owner, groupBusy, floating])

  useEffect(() => {
    if (!view || !active || !focusPane || finding) return
    let cancelled = false
    void NSApplication.shared
      .then(async (app) => {
        if ((await app.isActive) && !cancelled) {
          const window = await app.keyWindow
          if (window && !cancelled) await window.makeFirstResponder(view as unknown as NSResponder)
          if (!cancelled) await view.evaluateJavaScript('window.terminalFocus?.()')
        }
      })
      .catch(() => {})
    return () => {
      cancelled = true
    }
  }, [view, active, focusPane, focusRequest, finding, restoreFocusRequest])

  useEffect(() => {
    setView(null)
    setMenu(null)
    setBar(null)
    setRendererReady(false)
    let disposed = false
    const shellRestore = new AbortController()
    let controller: Awaited<WKWebViewConfiguration['userContentController']> | undefined
    let bridge: TerminalBridge | undefined
    let history: ReturnType<typeof createTerminalHistoryBinding> | undefined
    let messages = Promise.resolve()
    let reading = 0
    let tailTimer: ReturnType<typeof setTimeout> | undefined
    let tailVersion = 0
    let lastTailAt = 0
    void (async () => {
      const path =
        ProcessInfo.processInfo.environment.GODDARD_ONE_TERMINAL_ASSETS ||
        (Bundle.main.resourcePath ? `${Bundle.main.resourcePath}/terminal` : null)
      const data = path && FileManager.default.contents(`${path}/index.html`)
      if (!data) throw new Error('Terminal renderer assets are unavailable.')
      const config = await WKWebViewConfiguration.init()
      controller = await config.userContentController
      const webview = await WKWebView.initFrameConfiguration(
        { x: 0, y: 0, width: 0, height: 0 },
        config,
      )
      if (disposed) return
      history = createTerminalHistoryBinding({
        enabled: () =>
          !disposed && retainRef.current() && (callbacks.current.historyAllowed?.() ?? true),
        finalAllowed: () =>
          latestClient.current === client &&
          retainRef.current() &&
          (callbacks.current.historyAllowed?.() ?? true),
        isTargetCurrent: (scope, savedId) =>
          latestHistory.current.scope === scope && latestHistory.current.id === savedId,
        readSnapshot: () => webview.evaluateJavaScript('window.terminalSnapshot()'),
        open: terminalHistory,
        readLegacy: () => (legacyScrollbackId ? readMacLegacyScrollback(legacyScrollbackId) : ''),
        failed: () => callbacks.current.onError('Could not save terminal history.'),
      })
      historyBinding.current = history
      history.bind(latestHistory.current.scope, latestHistory.current.id)
      function refreshTail(final: boolean) {
        const preview = callbacks.current.commandPreview
        if (disposed || !preview || (!final && !callbacks.current.previewVisible)) return
        if (tailTimer !== undefined) {
          if (!final) return
          clearTimeout(tailTimer)
          tailTimer = undefined
        }
        const wait = lastTailAt + 125 - Date.now()
        if (!final && wait > 0) {
          tailTimer = setTimeout(() => {
            tailTimer = undefined
            refreshTail(false)
          }, wait)
          return
        }
        lastTailAt = Date.now()
        const version = ++tailVersion
        void webview.evaluateJavaScript('window.terminalCommandTail?.()').then(text => {
          if (disposed || version !== tailVersion || typeof text !== 'string') return
          if (!final || text) preview.text = text
        }).catch(() => {}) // An older terminal renderer can still run the command.
      }
      bridge = new TerminalBridge(
        client,
        id,
        owner,
        cwd,
        {
          pendingMessages: () => messages,
          pasteMode: () => webview.evaluateJavaScript('window.terminalPreparePaste()'),
          pasted: () => {
            void webview.evaluateJavaScript('window.terminalInserted(true)').catch(() => {})
          },
          write: async (base64) => {
            await webview.evaluateJavaScript(
              `window.terminalWrite(${JSON.stringify(base64)}, ${!!callbacks.current.onServer})`,
            )
            history?.changed()
          },
          title: (title) => callbacks.current.onTitle(title),
          shellEvent: (event) => {
            if (event.type === 'disconnected') {
              setBar(previous => previous?.state.phase === 'sending' ||
                previous?.state.phase === 'unconfirmed' ? previous : null)
              setMenu(null)
            }
            callbacks.current.onShellEvent(event)
          },
          commandClaim,
          commandTail: refreshTail,
          commandFinished: (code) => callbacks.current.onCommandFinished?.(code),
          commandRun: (action) => {
            const task = commandOwner.current.commandTask()
            if (owner && task?.id !== owner) return
            recordOperation(client, task, action)
          },
          missingOnRestore: firstRestore.current
            ? missingShellHandler(
                client,
                { command, commandTerminal },
                originalDirectory.current,
                restoreRoot,
                {
                  workspace: owner ? { owner, signal: shellRestore.signal } : undefined,
                  current: () => !disposed && latestClient.current === client,
                  restore: directory => callbacks.current.onMissing(directory),
                  error: message => callbacks.current.onError(message),
                },
              )
            : undefined,
          exit: () => {
            commandReviews?.delete(id)
            setBar(null)
            callbacks.current.onExit()
          },
          error: (message) => callbacks.current.onError(message),
          recovered: (message) => callbacks.current.onRecovered?.(message),
          shortcut: (shortcut) => callbacks.current.onShortcut(shortcut),
          openServer: (inTab) => {
            if (commandOwner.current.active) callbacks.current.onOpenServer?.(inTab)
          },
          focus: (focused) => callbacks.current.onFocusChange(focused),
          escape: (action, deadline) => callbacks.current.onEscape(action, deadline),
          reset: async () => {
            await webview.evaluateJavaScript('window.terminalReset?.()')
          },
          starting: () => {
            if (command) attemptedCommand.current = true
          },
          started: () => {
            callbacks.current.onStarted?.()
            firstRestore.current = false
            started.current = true
            history?.started()
            setRendererReady(true)
          },
        },
        started.current || attemptedCommand.current,
        command,
        commandOwner.current.shell,
        syncCommand ? 'sync-base' : commandTerminal ? 'terminal-command' : undefined,
      )
      currentBridge.current = bridge
      workspaceFollowers?.set(id, () => !reading && !!bridge?.canFollowWorkspace)
      await controller.addName(
        {
          userContentControllerDidReceive: (_controller, message) => {
            // Capture before waiting for earlier clipboard work or reading this
            // message's frame and body, which can outlive a daemon connection.
            const epoch = bridge?.inputEpoch ?? null
            reading++
            messages = messages
              .then(async () => {
                if (disposed || !(await (await message.frameInfo).isMainFrame)) return
                const body = await message.body
                if (disposed) return
                if (
                  body &&
                  typeof body === 'object' &&
                  'type' in body &&
                  body.type === 'copySelection'
                ) {
                  if (
                    terminalPreferences.copyOnSelect &&
                    'text' in body &&
                    typeof body.text === 'string' &&
                    body.text &&
                    !(await One.Clipboard.setString(body.text))
                  ) {
                    throw new Error('Could not copy to clipboard.')
                  }
                  return
                }
                if (body && typeof body === 'object' && 'type' in body) {
                  if (body.type === 'openTerminalLink' && 'value' in body && typeof body.value === 'string') {
                    const owner = commandOwner.current
                    if (!owner.active || !epoch || epoch !== bridge?.inputEpoch) return
                    const target = terminalLinkTarget(body.value, localFiles && !remote ? {
                      home: NSURL.initString(FileManager.default.homeDirectoryForCurrentUser)?.path ?? '',
                      cwd: owner.shell.workingDirectory || cwd,
                      exists: path => FileManager.default.fileExistsAtPath(path),
                    } : undefined)
                    if (target?.kind === 'url') await One.Linking.open(target.url)
                    else if (target?.kind === 'file') revealWorkspacePath(target.path)
                    return
                  }
                  if (body.type === 'server' && 'url' in body && typeof body.url === 'string') {
                    const url = localServerURL(body.url)
                    if (url) callbacks.current.onServer?.(url)
                    return
                  }
                  if (body.type === 'fontSize' && 'action' in body) {
                    const action = body.action
                    if (isFontAction(action)) applyFontAction(action)
                    return
                  }
                  if (body.type === 'commandMode') {
                    if (epoch && epoch === bridge?.inputEpoch &&
                        'watch' in body && body.watch === modeWatch.current &&
                        'bracketed' in body && typeof body.bracketed === 'boolean')
                      modeBar.current?.updateHint(body.bracketed)
                    return
                  }
                  if (body.type === 'historyChanged') {
                    history?.cleared()
                    return
                  }
                  if (body.type === 'commandOpen' || body.type === 'terminalMenu') {
                    if (!epoch || epoch !== bridge?.inputEpoch) return
                    const target = bridge?.commandTarget(epoch)
                    const input = target ? {
                      ...target,
                      insert: (data: string, paste = false) => target.insert(data).then(confirmed => {
                        if (confirmed && !disposed && bridge?.inputEpoch === epoch)
                          void webview.evaluateJavaScript(`window.terminalInserted(${paste})`).catch(() => {})
                        return confirmed
                      }),
                    } : null
                    const generate = () => {
                      const owner = commandOwner.current
                      if (!input?.current() || !owner.active) return
                      const task = owner.commandTask()
                      setFind(null)
                      void webview.evaluateJavaScript("window.terminalFind?.('', 0)").catch(() => {})
                      setBarFocus(value => value + 1)
                      setBar(previous => {
                        if (previous) return previous
                        const close = () => setBar(null)
                        const recovered = commandReviews && recoverTerminalCommand(commandReviews, id, owner.locale, close)
                        return recovered ?? createTerminalCommand({
                          recovery: commandReviews && { reviews: commandReviews, id },
                          client, task: () => commandOwner.current.commandTask(),
                          get cwd() { return commandOwner.current.shell.workingDirectory || cwd },
                          shell: command?.shell?.trim() || (remote ? 'ssh' : ProcessInfo.processInfo.environment.SHELL),
                          current: () => !disposed && input.current() && commandOwner.current.active &&
                            commandOwner.current.commandTask()?.id === task?.id,
                          context: () => input.context(() => webview.evaluateJavaScript('window.terminalCommandContext()')),
                          mode: () => input.mode(() => webview.evaluateJavaScript('window.terminalMode()')),
                          insert: input.insert,
                          close,
                        }, owner.locale)
                      })
                    }
                    if (body.type === 'commandOpen') generate()
                    else if (commandOwner.current.active) {
                      setMenu(terminalMenu(body, commandOwner.current.locale, {
                        input: input && { ...input, insert: data => input.insert(data, true) },
                        active: () => !disposed && commandOwner.current.active,
                        clipboard: () => NSPasteboard.general.string(NSPasteboard_PasteboardType.string),
                        copy: text => One.Clipboard.setString(text),
                        preparePaste: () => webview.evaluateJavaScript('window.terminalPreparePaste()'),
                        selectAll: () => webview.evaluateJavaScript('window.terminalSelectAll()'),
                        generate,
                        error: message => callbacks.current.onError(message),
                      }))
                    }
                    return
                  }
                  if (body.type === 'findOpen') {
                    setBar(null)
                    setFindFocus((value) => value + 1)
                    setFind((previous) => previous ?? { query: '' })
                    return
                  }
                  if (
                    body.type === 'findResult' &&
                    'query' in body &&
                    'current' in body &&
                    'total' in body &&
                    'limited' in body
                  ) {
                    const { current, total, limited, query } = body
                    if (
                      typeof total !== 'number' || typeof limited !== 'boolean' ||
                      (current !== null && typeof current !== 'number')
                    ) return
                    setFind((previous) =>
                      previous && previous.query === query
                        ? { query, result: { current, total, limited } }
                        : previous,
                    )
                    return
                  }
                }
                if (
                  !started.current &&
                  retain() &&
                  body &&
                  typeof body === 'object' &&
                  'type' in body &&
                  body.type === 'ready'
                ) {
                  // Render history before opening the new PTY. Never send it
                  // through the bridge's input or shell-integration parser.
                  try {
                    const restored = history?.initial()
                    if (restored && (callbacks.current.historyAllowed?.() ?? true)) {
                      if (restored.text)
                        await webview.evaluateJavaScript(
                          'window.terminalRestore(' + JSON.stringify(restored.text) + ')',
                        )
                      history?.restored(restored)
                    }
                  } catch {
                    // Missing or unreadable history must not block launch.
                  }
                  if (disposed) return
                }
                bridge?.receive(body, epoch)
              })
              .catch((cause) => {
                if (!disposed)
                  callbacks.current.onError(
                    cause instanceof Error ? cause.message : 'Terminal message failed.',
                  )
              })
              .finally(() => { reading-- })
          },
        },
        'terminal',
      )
      if (disposed) {
        await controller.removeScriptMessageHandlerForName('terminal')
        return
      }
      setView(webview)
      const html = terminalHtmlWithFont(
        new TextDecoder().decode(data),
        { family: fontFamilies.codeFontFamily, size: desktopFonts.terminalFontSize },
        desktopTheme.preview ?? desktopTheme.saved,
        terminalGridBindings(desktopShortcutProfile(), desktopTerminalShortcuts()),
      )
      await webview.loadHTMLString(html, null)
    })().catch((cause) => {
      if (!disposed)
        callbacks.current.onError(
          cause instanceof Error ? cause.message : 'Terminal could not start.',
        )
    })
    return () => {
      workspaceFollowers?.delete(id)
      currentBridge.current = null
      disposed = true
      shellRestore.abort()
      if (historyBinding.current === history) historyBinding.current = null
      clearTimeout(tailTimer)
      history?.dispose()
      if (controller) void controller.removeScriptMessageHandlerForName('terminal').catch(() => {})
      if (bridge && (latestClient.current !== client || retain())) {
        bridge.detach()
        return
      }
      if (bridge)
        void bridge.close().then(
          () => callbacks.current.onDisposed(true),
          () => callbacks.current.onDisposed(false),
        )
      else callbacks.current.onDisposed(!started.current)
    }
  }, [client, id, owner, cwd, command, commandTerminal, commandClaim, syncCommand, commandReviews])

  return view ? (
    <>
      {find && (
        <TerminalFind
          {...find}
          focusRequest={findFocus}
          search={search}
          close={() => {
            search('', 0)
            setFind(null)
          }}
        />
      )}
      <div className={commandStyles.surface}>
        <macOS.AppKitView key="terminal" view={view} style={{ flex: 1 }} />
        {menu && (
          <TerminalMenuPopup
            menu={menu}
            close={restore => {
              setMenu(null)
              if (restore) setRestoreFocusRequest(value => value + 1)
            }}
          />
        )}
        {bar && (
          <TerminalCommandBar
            bar={bar}
            focus={barFocus}
            floating={floating}
            close={() => onShortcut(floating ? 'close-docked' : 'close')}
          />
        )}
      </div>
    </>
  ) : null
}
