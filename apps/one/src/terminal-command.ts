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

// Owned by a live dock, never serialized with the terminal layout. A new
// renderer can recover text but cannot use the original shell or provider.
export type TerminalCommandReviews = Map<string, { text: string }>

type CommandHost = {
  recovery?: { reviews: TerminalCommandReviews; id: string }
  client: WakuClient
  task: () => AgentSession | null
  cwd: string
  shell?: string | null
  context: () => Promise<unknown>
  mode: () => Promise<unknown>
  current: () => boolean
  insert: (data: string) => Promise<boolean>
  close: () => void
}

function commandState() {
  return proxy({
    phase: 'describe' as 'describe' | 'generating' | 'review' | 'sending' | 'unconfirmed',
    text: '',
    provider: '',
    error: '',
    bracketed: false,
  })
}

export function recoverTerminalCommand(
  reviews: TerminalCommandReviews,
  id: string,
  locale: DesktopLocale,
  close: () => void,
): ReturnType<typeof createTerminalCommand> | null {
  const review = reviews.get(id)
  if (!review) return null
  const state = commandState()
  state.text = review.text
  state.phase = 'unconfirmed'
  state.error = desktopText(locale, 'terminal_command.unconfirmed')
  let disposed = false
  return {
    state,
    async confirm() {},
    updateHint() {},
    dismiss() {
      if (disposed || (reviews.has(id) && reviews.get(id) !== review)) return
      disposed = true
      reviews.delete(id)
      close()
    },
    dispose() { disposed = true },
  }
}

export function createTerminalCommand(host: CommandHost, locale: DesktopLocale) {
  const { client, recovery } = host
  const state = commandState()
  let pending: { text: string } | undefined
  let closed = false
  let inserting = false
  let reviewDirectory: string | undefined
  const current = () => !closed && host.current() && client.connected
  function check(directory = reviewDirectory) {
    if (!current() || (directory !== undefined && host.cwd !== directory))
      throw new Error('The terminal changed. Reopen the command bar.')
  }
  function forget() {
    if (pending && recovery && recovery.reviews.get(recovery.id) === pending)
      recovery.reviews.delete(recovery.id)
  }
  function dismiss() {
    if (closed) return
    closed = true
    forget()
    host.close()
  }
  async function generate(request: string) {
    if (!request) return
    // Resolve the live selection on Enter, before any settings or probe request.
    const task = host.task()
    if (!task) throw new Error(desktopText(locale, 'terminal_command.agent_unavailable'))
    const cwd = host.cwd
    const shell = host.shell?.trim().split('/').pop() || null
    const owner = {
      id: task.id,
      provider: task.provider,
      model: task.model,
      effort: task.reasoning_effort,
    }
    function checkGeneration() {
      check(cwd)
      const next = host.task()
      if (
        !next ||
        owner.id !== next.id ||
        owner.provider !== next.provider ||
        owner.model !== next.model ||
        owner.effort !== next.reasoning_effort
      )
        throw new Error('The task model changed. Try again.')
      return true
    }
    state.phase = 'generating'
    try {
      const scrollback = await host.context()
      checkGeneration()
      const invocation = await generationInvocation(
        client,
        task,
        desktopText(locale, 'terminal_command.agent_unavailable'),
        checkGeneration,
      )
      checkGeneration()
      const reply = await client.request({
        type: 'workspace',
        operation: {
          type: 'generateTerminalCommand',
          cwd,
          request,
          invocation,
          scrollback: typeof scrollback === 'string' && scrollback.trim() ? scrollback : null,
          shell,
        },
      })
      checkGeneration()
      if (
        reply.type !== 'workspace' ||
        reply.result.type !== 'terminalCommand' ||
        !reply.result.command.trim()
      )
        throw new Error('Could not generate a terminal command.')
      // Output can keep streaming while the command is being generated.
      // Only insertion needs a stable, freshly sampled terminal mode.
      state.text = reply.result.command.replace(/\r\n?/g, '\n')
      state.provider = generationProviders[invocation.provider]
      reviewDirectory = cwd
      state.phase = 'review'
    } catch (error) {
      state.phase = 'describe'
      throw error
    }
  }
  async function confirm(run: boolean) {
    if (closed || inserting || state.phase === 'generating' || state.phase === 'unconfirmed') return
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
      const bracketed = mode === 'bracketed'
      state.bracketed = bracketed
      if (!bracketed && text.includes('\n'))
        throw new Error(desktopText(locale, 'terminal_command.multiline_blocked'))
      const pasted = bracketed ? '\x1b[200~' + text + '\x1b[201~' : text
      const delivery = host.insert(pasted + (run ? '\r' : ''))
      if (recovery) {
        pending = { text: state.text }
        recovery.reviews.set(recovery.id, pending)
      }
      state.phase = 'sending'
      const confirmed = await delivery
      if (closed) {
        if (confirmed) forget()
        return
      }
      if (confirmed) return dismiss()
      unconfirmed()
    } catch (error) {
      if (closed) return
      if (state.phase === 'sending') unconfirmed()
      else state.error = error instanceof Error ? error.message : String(error)
    } finally {
      inserting = false
    }
  }
  // The shell may already have run the command. Preserve it for copying
  // without allowing another Enter to repeat the write.
  function unconfirmed() {
    state.phase = 'unconfirmed'
    state.error = desktopText(locale, 'terminal_command.unconfirmed')
  }
  return {
    state,
    confirm,
    updateHint(bracketed: boolean) {
      if (!current()) return
      state.bracketed = bracketed
      if (bracketed && state.error === desktopText(locale, 'terminal_command.multiline_blocked'))
        state.error = ''
    },
    dismiss,
    dispose: () => {
      closed = true
    },
  }
}
