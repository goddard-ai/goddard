import type { TerminalTitleEvent } from './terminal-title'

export type TerminalShellEvent =
  | Exclude<TerminalTitleEvent, { type: 'title' | 'cwd' }>
  | { type: 'cwd'; path: string; previousCheckout?: string }
  | { type: 'disconnected' }

export type TerminalShellState = {
  workingDirectory: string
  previousCheckout?: string
  running: boolean
  initial?: 'launching' | 'restoring'
  lastExit: number | null
}

export function initialTerminalShell(
  workingDirectory: string,
  command: boolean,
): TerminalShellState {
  return command
    ? { workingDirectory, running: true, initial: 'launching', lastExit: null }
    : { workingDirectory, running: false, lastExit: null }
}

export function terminalCloseReason(
  panes: readonly { shell: TerminalShellState; exited: boolean; deferred?: boolean }[],
  connected: boolean,
) {
  const live = panes.filter((pane) => !pane.exited && !pane.deferred)
  if (live.some((pane) => pane.shell.running)) return 'running'
  if (live.some((pane) => !connected || pane.shell.initial === 'restoring')) return 'unknown'
  return null
}

export function terminalCancelFocus(
  targets: readonly string[] | null,
  preferred: string | null,
  visible: (id: string) => boolean,
) {
  if (preferred && targets?.includes(preferred) && visible(preferred)) return preferred
  return targets?.find(visible)
}

/** A shell's first prompt may report an exit without a preceding command. */
export function applyTerminalShellEvent(
  state: TerminalShellState,
  event: TerminalShellEvent,
): TerminalShellState {
  switch (event.type) {
    case 'disconnected':
      // The next attachment may miss a begin marker from the disconnected interval.
      return state.running ? state : { ...state, initial: 'restoring' }
    case 'cwd':
      if (event.path === state.workingDirectory && state.initial !== 'restoring') return state
      return {
        ...state,
        workingDirectory: event.path,
        previousCheckout: event.previousCheckout ?? state.previousCheckout,
        initial: state.initial === 'restoring' ? undefined : state.initial,
      }
    case 'begin':
      return { ...state, running: true, initial: undefined }
    case 'end':
      // A custom command is busy even before its first begin. Bash emits
      // an unmatched end at startup, which must not mark that launch idle.
      if (state.initial === 'launching') return state
      if (state.initial === 'restoring') return { ...state, initial: undefined }
      return state.running ? { ...state, running: false, lastExit: event.code } : state
    case 'command-exit':
      return { ...state, running: false, initial: undefined, lastExit: event.code }
  }
}

/** Prompt initialization is not a command completion. */
export function successfulTerminalCompletion(
  state: TerminalShellState,
  event: TerminalShellEvent,
): boolean {
  return (
    (event.type === 'command-exit' ||
      (event.type === 'end' && state.running && state.initial !== 'launching')) &&
    event.code === 0
  )
}
