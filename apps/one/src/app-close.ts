import type { AgentSession } from '@waku/client'
import { branchBusy } from './branch-choice'
import { desktopText, type DesktopLocale } from './desktop-language'

export type CloseIntent = 'quit' | 'hide'
export type CloseWarning = { intent: CloseIntent; sessions: number; terminals: number }

// Closing the last macOS window hides the application. AppKit hiding and
// minimizing a One window are independent, so an external visit may need both.
export async function restoreDesktopWindow(
  application: () => PromiseLike<{
    isHidden: boolean | PromiseLike<boolean>
    unhide(sender: null): unknown
  }>,
  current: () => { state: { mode: string }; focus(): unknown } | null,
) {
  const app = await application()
  if ((await app.isHidden) && current()) await app.unhide(null)
  const window = current()
  if (window?.state.mode === 'minimized') await window.focus()
}

// The primary catalog does not contain SSH tasks. Attached daemons, friend
// watches and remote PTYs survive the desktop process.
export function closeWarning(
  intent: CloseIntent,
  managed: boolean,
  tasks: readonly Pick<AgentSession, 'status' | 'friend_peer_id'>[],
  panes: readonly {
    remote?: object
    exited: boolean
    deferred?: boolean
    shell: { running: boolean }
  }[],
): CloseWarning | null {
  if (!managed) return null
  const sessions = tasks.filter((task) => !task.friend_peer_id && branchBusy(task.status)).length
  const terminals = panes.filter(
    (pane) => !pane.remote && !pane.exited && !pane.deferred && pane.shell.running,
  ).length
  return sessions || terminals ? { intent, sessions, terminals } : null
}

export function closeMessage(locale: DesktopLocale, { intent, sessions, terminals }: CloseWarning) {
  const app = 'Goddard'
  const lines: string[] = []
  if (sessions)
    lines.push(
      desktopText(
        locale,
        sessions === 1 ? 'app_close.busy_sessions_one' : 'app_close.busy_sessions_many',
        { count: sessions },
      ),
    )
  if (terminals)
    lines.push(
      desktopText(
        locale,
        terminals === 1 ? 'app_close.busy_terminals_one' : 'app_close.busy_terminals_many',
        { count: terminals },
      ),
    )
  if (intent === 'hide') lines.push(desktopText(locale, 'app_close.hide_consequence'))
  else {
    if (sessions) lines.push(desktopText(locale, 'app_close.sessions_consequence_local', { app }))
    if (terminals) lines.push(desktopText(locale, 'app_close.terminals_consequence'))
  }
  return {
    title: desktopText(
      locale,
      intent === 'quit' ? 'app_close.quit_title' : 'app_close.close_title',
      { app },
    ),
    label: desktopText(locale, intent === 'quit' ? 'menu.quit' : 'menu.close_window', { app }),
    lines,
  }
}

// One waits for a boolean per native request. A new gesture supersedes the
// previous request, and an old dialog callback must never answer the new one.
export function closeRequests(quitWaitMs = 2000) {
  let generation = 0
  let pending: { warning: CloseWarning; resolve: (allowed: boolean) => void } | undefined
  function answer(warning: CloseWarning | null, allowed: boolean) {
    if (!pending || pending.warning !== warning) return false
    pending.resolve(allowed)
    pending = undefined
    return true
  }
  return {
    async ask(warning: CloseWarning | null, beforeQuit?: () => Promise<void>) {
      const request = ++generation
      pending?.resolve(false)
      pending = undefined
      if (warning) {
        const allowed = await new Promise<boolean>((resolve) => {
          pending = { warning, resolve }
        })
        if (!allowed || request !== generation) return false
      }
      if (beforeQuit) {
        // A stalled daemon must not prevent a confirmed quit indefinitely.
        let timer: ReturnType<typeof setTimeout> | undefined
        try {
          await Promise.race([
            beforeQuit(),
            new Promise<void>((resolve) => { timer = setTimeout(resolve, quitWaitMs) }),
          ])
        } finally {
          if (timer !== undefined) clearTimeout(timer)
        }
      }
      return request === generation
    },
    cancel() {
      generation++
      if (pending) answer(pending.warning, false)
    },
    answer,
  }
}

// Allowing One to close this window unmounts the workspace and stops its
// managed daemon. Hide our single window instead and always veto teardown.
export async function handleWindowClose(approval: Promise<boolean>, hide: () => Promise<void>) {
  if (await approval) await hide()
  return false
}
