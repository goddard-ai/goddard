import type { TerminalTitleEvent } from './terminal-title'

export type TerminalShellState = {
  workingDirectory: string
  running: boolean
  lastExit: number | null
}

/** A shell's first prompt may report an exit without a preceding command. */
export function applyTerminalShellEvent(
  state: TerminalShellState,
  event: Exclude<TerminalTitleEvent, { type: 'title' }>,
): TerminalShellState {
  switch (event.type) {
    case 'cwd':
      return event.path === state.workingDirectory
        ? state
        : { ...state, workingDirectory: event.path }
    case 'begin':
      return { ...state, running: true }
    case 'end':
      return state.running ? { ...state, running: false, lastExit: event.code } : state
    case 'command-exit':
      return { ...state, running: false, lastExit: event.code }
  }
}

/** Prompt initialization is not a command completion. */
export function successfulTerminalCompletion(
  state: TerminalShellState,
  event: Exclude<TerminalTitleEvent, { type: 'title' }>,
): boolean {
  return (
    (event.type === 'command-exit' || (event.type === 'end' && state.running)) && event.code === 0
  )
}
