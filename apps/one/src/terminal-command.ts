import type { AgentSession, WakuClient } from '@waku/client'
import { proxy } from 'onyxia/valtio'
import { desktopText, type DesktopLocale } from './desktop-language'
import { generationInvocation, generationProviders } from './generation-invocation'

export function terminalCommandKey(
  event: {
    key: string
    metaKey: boolean
    ctrlKey: boolean
    altKey: boolean
    shiftKey: boolean
  },
  composing: boolean,
) {
  if (composing || event.ctrlKey || event.altKey || event.shiftKey) return null
  if (event.key === 'Escape' && !event.metaKey) return 'dismiss'
  if (event.key === 'Enter') return event.metaKey ? 'run' : 'confirm'
  return null
}

type CommandHost = {
  client: WakuClient
  task: AgentSession | null
  cwd: string
  shell?: string | null
  context: () => Promise<unknown>
  mode: () => Promise<unknown>
  current: () => boolean
  insert: (data: string) => void
  close: () => void
}

export function createTerminalCommand(host: CommandHost, locale: DesktopLocale) {
  const { client, task, cwd } = host
  const state = proxy({
    phase: 'describe' as 'describe' | 'generating' | 'review',
    text: '',
    provider: '',
    error: '',
    bracketed: false,
  })
  let closed = false
  let inserting = false
  const current = () => !closed && host.current() && client.connected
  function check() {
    if (!current()) throw new Error('The terminal changed. Reopen the command bar.')
  }
  function dismiss() {
    closed = true
    host.close()
  }
  async function generate(request: string) {
    if (!request) return
    state.phase = 'generating'
    try {
      const invocation = await generationInvocation(
        client,
        task,
        desktopText(locale, 'terminal_command.agent_unavailable'),
        current,
      )
      check()
      const scrollback = await host.context()
      check()
      const reply = await client.request({
        type: 'workspace',
        operation: {
          type: 'generateTerminalCommand',
          cwd,
          request,
          invocation,
          scrollback: typeof scrollback === 'string' && scrollback.trim() ? scrollback : null,
          shell: host.shell?.trim().split('/').pop() || null,
        },
      })
      check()
      if (
        reply.type !== 'workspace' ||
        reply.result.type !== 'terminalCommand' ||
        !reply.result.command.trim()
      )
        throw new Error('Could not generate a terminal command.')
      const mode = await host.mode()
      check()
      state.bracketed = mode === 'bracketed'
      state.text = reply.result.command.replace(/\r\n?/g, '\n')
      state.provider = generationProviders[invocation.provider]
      state.phase = 'review'
    } catch (error) {
      state.phase = 'describe'
      throw error
    }
  }
  async function confirm(run: boolean) {
    if (closed || inserting || state.phase === 'generating') return
    state.error = ''
    try {
      check()
      const text = state.text.trim()
      if (state.phase === 'describe') {
        await generate(text)
        return
      }
      if (!text) return dismiss()
      // Never allow control bytes to terminate bracketed paste or simulate Enter.
      if (/[\x00-\x09\x0b-\x1f\x7f-\x9f]/.test(text))
        throw new Error('Remove control characters before inserting this command.')
      inserting = true
      const mode = await host.mode()
      check()
      if (state.text.trim() !== text) return
      if (mode !== 'plain' && mode !== 'bracketed')
        throw new Error('Return to the shell prompt before inserting a command.')
      state.bracketed = mode === 'bracketed'
      if (!state.bracketed && text.includes('\n'))
        throw new Error(desktopText(locale, 'terminal_command.multiline_blocked'))
      const pasted = state.bracketed ? '\x1b[200~' + text + '\x1b[201~' : text
      host.insert(pasted + (run ? '\r' : ''))
      dismiss()
    } catch (error) {
      if (!closed) state.error = error instanceof Error ? error.message : String(error)
    } finally {
      inserting = false
    }
  }
  return {
    state,
    confirm,
    dismiss,
    dispose: () => {
      closed = true
    },
  }
}
