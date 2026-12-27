import { proxy, ref } from 'onyxia/valtio'
import type { ProviderKind, CustomCommand, WakuClient } from '@waku/client'
import { setups } from './coding-setup'
import { agents } from './coding-providers'
import { desktopText, type DesktopLocale } from './desktop-language'
import { terminalHome } from './terminal-home'
import {
  applyTerminalShellEvent,
  initialTerminalShell,
  successfulTerminalCompletion,
  type TerminalShellState,
  type TerminalShellEvent,
} from './terminal-shell-state'

export type Maintenance = 'setup' | 'update'

export function maintenanceScript(kind: ProviderKind, installed: boolean, action: Maintenance) {
  const setup = setups[kind]
  if (action === 'update') return installed ? (setup.update ?? setup.install) : null
  if (installed) return setup.sign_in ?? null
  return setup.sign_in ? setup.install + ' && ' + setup.sign_in : setup.install
}

type Run = {
  id: string
  action: Maintenance
  command: CustomCommand
  focus: number
  cwd?: string
  shell?: TerminalShellState
  started: boolean
  error?: string
}

// The renderer signals readiness before the daemon acknowledges startup.
// Once the request may have been sent, only reclaim the PTY on later visits.
// A lost reply must never cause a second installation.
export function codingTerminals(client: WakuClient | null, external: boolean) {
  const state = proxy({
    runs: {} as Partial<Record<ProviderKind, Run>>,
    checks: {} as Partial<Record<ProviderKind, number>>,
  })
  function check(kind: ProviderKind) {
    state.checks[kind] = (state.checks[kind] ?? 0) + 1
  }
  function current(kind: ProviderKind, id: string) {
    const run = state.runs[kind]
    return run?.id === id ? run : undefined
  }
  function close(kind: ProviderKind, id: string, exited = false) {
    if (!current(kind, id)) return
    delete state.runs[kind]
    if (exited) check(kind)
  }
  async function launch(
    kind: ProviderKind,
    installed: boolean,
    action: Maintenance,
    locale: DesktopLocale,
  ) {
    if (external || !client?.connected) return
    const existing = state.runs[kind]
    if (existing) {
      existing.focus++
      return
    }
    const script = maintenanceScript(kind, installed, action)
    if (!script) return
    const id = crypto.randomUUID()
    const name = desktopText(
      locale,
      action === 'update' ? 'providers.update_terminal_title' : 'providers.setup_terminal_title',
      { provider: agents[kind][0] },
    )
    state.runs[kind] = {
      id,
      action,
      focus: 1,
      started: false,
      command: ref<CustomCommand>({
        id: crypto.randomUUID(),
        name,
        script,
        icon: 'download',
        close_on_success: true,
      }),
    }
    try {
      const cwd = await terminalHome(client)
      const run = current(kind, id)
      if (!run) return
      if (!client.connected) throw new Error()
      run.shell = initialTerminalShell(cwd, true)
      run.cwd = cwd
    } catch {
      const run = current(kind, id)
      if (run) run.error = 'Could not determine the daemon home directory.'
    }
  }
  function event(kind: ProviderKind, id: string, event: TerminalShellEvent) {
    const run = current(kind, id)
    if (!run?.shell) return
    if (successfulTerminalCompletion(run.shell, event)) {
      close(kind, id, true)
      return
    }
    const wasRunning = run.shell.running
    run.shell = applyTerminalShellEvent(run.shell, event)
    if (event.type === 'command-exit' || (wasRunning && !run.shell.running)) check(kind)
  }
  function dismissUnstarted() {
    for (const kind of Object.keys(state.runs) as ProviderKind[]) {
      const run = state.runs[kind]
      if (run && !run.started) close(kind, run.id)
    }
  }
  return { state, current, launch, close, event, dismissUnstarted }
}
export type CodingTerminals = ReturnType<typeof codingTerminals>
