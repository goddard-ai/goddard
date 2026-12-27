import type { TerminalTitleEvent } from './terminal-title'

export type TerminalShellEvent =
  Exclude<TerminalTitleEvent, { type: 'title' }> | { type: 'disconnected' }

export type TerminalShellState = {
  workingDirectory: string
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
      if (state.initial === 'restoring')
        return { ...state, workingDirectory: event.path, initial: undefined }
      return event.path === state.workingDirectory
        ? state
        : { ...state, workingDirectory: event.path }
    case 'begin':
      return { workingDirectory: state.workingDirectory, running: true, lastExit: state.lastExit }
    case 'end':
      // A custom command is busy even before its first begin. Bash emits
      // an unmatched end at startup, which must not mark that launch idle.
      if (state.initial === 'launching') return state
      if (state.initial === 'restoring') return { ...state, initial: undefined }
      return state.running ? { ...state, running: false, lastExit: event.code } : state
    case 'command-exit':
      return { workingDirectory: state.workingDirectory, running: false, lastExit: event.code }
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
