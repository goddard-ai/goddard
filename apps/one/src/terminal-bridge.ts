import { terminalTailLimit } from './terminal-replay'
import { terminalPaste } from './terminal-paste'
import { isWorkspaceShortcut, type TerminalShortcut } from './terminal-shortcuts'
import { encodeUtf8 } from './utf8'
import { invalidateCheckout } from './workspace-invalidation'
import type { CustomCommand, WakuClient } from '@waku/client'
import { TerminalCheckout, type CheckoutTarget } from './terminal-checkout'
import { TerminalSession } from './terminal-session'
import { observeCommandClaim, TerminalTitleParser, type CommandClaim } from './terminal-title'
import { initialTerminalShell, type TerminalShellEvent } from './terminal-shell-state'

type TerminalAction = 'sync-base' | 'terminal-command'

export type TerminalBridgeShortcut = TerminalShortcut | 'close-docked' | 'stop-task'

/** Owns message ordering and the lifetime of one renderer and daemon PTY. */
export class TerminalBridge {
  private readonly session: TerminalSession
  private operations = Promise.resolve()
  private output = Promise.resolve()
  private readonly checkout: TerminalCheckout
  private inputRevision = 0
  private pristine: boolean
  private exited = false
  private ready = false
  private disposed = false
  private closeRequested = false

  constructor(
    client: WakuClient,
    id: string,
    owner: string | undefined,
    cwd: string,
    private readonly events: {
      write: (base64: string) => Promise<void>
      pasteMode?: () => Promise<unknown>
      pasted?: () => void
      // Return the current queue tail, stable until WebKit posts another message.
      pendingMessages?: () => Promise<void>
      title: (title: string) => void
      shellEvent?: (event: TerminalShellEvent) => void
      commandRun?: (action: TerminalAction) => void
      commandClaim?: CommandClaim
      commandFinished?: (code: number | null) => void | false
      commandTail?: (final: boolean) => void
      exit: () => void
      error: (message: string) => void
      shortcut?: (shortcut: TerminalBridgeShortcut) => void
      focus?: (focused: boolean) => void
      openServer?: (inTab: boolean) => void
      escape?: (action: 'arm' | 'clear' | 'hide', deadline?: number) => void
      reset?: () => Promise<void>
      recovered?: (message: string) => void
      missingOnRestore?: () => void
      starting?: () => void
      started?: () => void
    },
    resume = false,
    command?: CustomCommand,
    shell = initialTerminalShell(cwd, !!command),
    // Restored command tabs retain their kind but never persist the script.
    launchAction: TerminalAction | undefined = command ? 'terminal-command' : undefined,
  ) {
    // SSH can replace the entire renderer after the daemon drained the
    // original begin and cwd markers. Keep the pane's last known state.
    this.pristine = !resume && !command && !launchAction
    this.checkout = new TerminalCheckout(client, shell)
    if (resume) this.events.shellEvent?.({ type: 'disconnected' })
    // A PTY can close after reporting status, or replay the marker on reconnect.
    const claim = events.commandClaim
    let awaitingStatus = !!command && !claim?.reported
    let failedChunk = false
    const finishCommand = (code: number | null) => {
      if (!awaitingStatus || this.disposed) return
      awaitingStatus = false
      failedChunk = code !== null && code !== 0
      const accepted = this.events.commandFinished?.(code)
      if (claim && code !== null) claim.code ??= code
      if (claim && accepted !== false) {
        claim.reported = true
        claim.prefix = new Uint8Array()
      }
      if (code === null) this.events.commandTail?.(true)
    }
    let completed = false
    let replaying = false
    const titles = new TerminalTitleParser((event) => {
      if (this.disposed) return
      if (event.type === 'title') this.events.title(event.title)
      else {
        if (event.type === 'begin') this.pristine = false
        const observed = this.checkout.observe(event)
        if (observed.completed) {
          completed = true
          // Custom commands are counted once on launch. A restored PTY can
          // replay many old prompt markers before live output resumes.
          if (!launchAction && !replaying && event.type === 'end')
            this.events.commandRun?.('terminal-command')
        }
        if (event.type === 'command-exit') finishCommand(event.code)
        this.events.shellEvent?.(observed.event)
      }
    })
    if (resume && claim) titles.write(claim.prefix)
    this.session = new TerminalSession(
      client,
      id,
      owner,
      cwd,
      {
        drained: claim ? bytes => {
          if (bytes.length >= terminalTailLimit && claim.prefix.length) titles.reset()
          observeCommandClaim(claim, bytes)
        } : undefined,
        reattached: () => {
          // A previous renderer may have drained the marker just before
          // detaching. The command shell can stay open after the script exits.
          if (claim?.code === undefined || !awaitingStatus || this.disposed) return
          finishCommand(claim.code)
          this.events.shellEvent?.({ type: 'command-exit', code: claim.code })
        },
        commandStartFailed: () => finishCommand(null),
        commandStarted: () => events.commandRun?.(launchAction ?? 'terminal-command'),
        output: (bytes, replay) => {
          replaying = replay
          titles.write(bytes)
          // A replay chunk can contain many completions. Invalidate once
          // using the original checkout, never a path from terminal output.
          if (completed) {
            completed = false
            invalidateCheckout(client, cwd, owner)
          }
          let binary = ''
          for (let index = 0; index < bytes.length; index += 32768)
            binary += String.fromCharCode(...bytes.subarray(index, index + 32768))
          const base64 = btoa(binary)
          // Read the failure screen only after the renderer has consumed
          // the bytes preceding the status marker, including this chunk.
          const final = failedChunk
          failedChunk = false
          this.output = this.output
            .then(async () => {
              if (this.disposed) return
              await this.events.write(base64)
              if (!this.disposed && (final || awaitingStatus)) this.events.commandTail?.(final)
            })
            .catch((cause) => this.fail(cause))
        },
        exit: () => {
          this.exited = true
          this.checkout.invalidate()
          // Exiting can unmount WebKit. Let queued writes reach it first.
          this.queueNotice(() => {
            finishCommand(claim?.code ?? null)
            if (!this.disposed) this.events.exit()
          })
        },
        // A renderer write can still be pending when a PTY fails. Keep
        // notices and their recovery in the same queue as the screen.
        error: (message) => this.queueNotice(() => this.events.error(message)),
        recovered: (message) => this.queueNotice(() => this.events.recovered?.(message)),
        missingOnRestore:
          events.missingOnRestore &&
          (() => {
            this.exited = true
            this.checkout.invalidate()
            if (!this.disposed) events.missingOnRestore?.()
          }),
        disconnected: () => {
          this.pristine = false
          this.checkout.invalidate()
          if (!this.disposed) this.events.shellEvent?.({ type: 'disconnected' })
        },
        reset: () => {
          this.checkout.invalidate()
          titles.reset()
          const reset = this.output.then(() => (this.disposed ? undefined : this.events.reset?.()))
          // Reattach must see the failure, but buffered output still needs a usable queue.
          this.output = reset.catch(() => {})
          return reset
        },
      },
      resume,
      command,
    )
  }

  navigate(target: CheckoutTarget, mode: () => Promise<unknown>) {
    if (this.disposed || !this.ready || this.exited) return
    const epoch = this.session.inputEpoch
    if (epoch === null) return
    const report = (cause: unknown) => {
      if (!this.disposed && !this.exited && this.session.inputEpoch === epoch)
        this.events.error(
          'Could not switch terminal checkout: ' +
            (cause instanceof Error ? cause.message : String(cause)),
        )
    }
    // A slow Git lookup must not hold up PTY keystrokes or resize events.
    let revision = this.inputRevision
    let sampled: Promise<void> | undefined
    let pasteMode: unknown
    const prepare = async () => {
      // Replay can change the directory and reset the previous checkout.
      // Resolve the destination only after those shell markers are applied.
      const attachment = this.session.pendingAttachment
      if (attachment) await attachment
      if (this.session.inputEpoch !== epoch || this.disposed || this.exited) return
      return this.checkout.prepare(
        target,
        async () => {
          // Ctrl-C can cause a new prompt to change paste mode. Reuse the
          // initial read only if no output arrived while sending it.
          if (sampled !== this.output) {
            sampled = this.output
            pasteMode = await this.checkedMode(epoch, revision, mode)
          }
          return pasteMode
        },
        async (data) => {
          // Echo from the inserted command is expected before the final Enter.
          if (data !== '\r') {
            if (revision !== this.inputRevision) throw new Error('terminal input changed; try again')
            if (sampled !== this.output) throw new Error('Terminal output changed. Try again.')
          }
          revision = ++this.inputRevision
          try {
            await this.session.write(encodeUtf8(data), epoch, 'confirmed')
          } catch (cause) {
            report(cause)
            this.cancelInput(epoch)
            throw cause
          }
        },
      )
    }
    void prepare().then((apply) => {
      if (apply) this.enqueue(() => apply().catch(report))
    }, report)
  }

  private async checkedMode(epoch: symbol | null, inputRevision: number, mode: () => Promise<unknown>) {
    const output = this.output
    await output
    if (this.disposed || this.exited || this.session.inputEpoch !== epoch) return null
    const value = await mode()
    // A key or paste may already be in WebKit's queue, behind a frame
    // check or clipboard operation. Drain only message decoding here.
    // PTY writes are queued behind this operation and must not be awaited.
    const pending = this.events.pendingMessages
    if (pending) {
      let batch: Promise<void>
      do {
        batch = pending()
        await batch
        if (this.disposed || this.exited || this.session.inputEpoch !== epoch) return null
      } while (inputRevision === this.inputRevision && batch !== pending())
    }
    if (inputRevision !== this.inputRevision)
      throw new Error('terminal input changed; try again')
    if (output !== this.output) throw new Error('Terminal output changed. Try again.')
    return value
  }

  // A reviewed command belongs to the same prompt and connection it was generated for.
  commandTarget(epoch: symbol | null) {
    const revision = this.inputRevision
    const current = () => this.ready && !this.disposed && !this.exited && epoch !== null &&
      this.inputEpoch === epoch && this.inputRevision === revision
    if (!current()) return null
    // A PTY can disable bracketed paste without any user input. The renderer
    // must have consumed the same output we sampled before accepting the text.
    let sampled: Promise<void> | undefined
    return {
      current,
      // Put the screen read between the output already received at Enter
      // and later PTY writes. Never hold this queue during provider lookup.
      context: async (read: () => Promise<unknown>) => {
        // A reconnect reset also uses the output queue. Wait outside it.
        const attachment = this.session.pendingAttachment
        if (attachment) await attachment
        if (!current()) throw new Error('The terminal input changed.')
        const snapshot = this.output.then(async () => {
          if (!current()) throw new Error('The terminal input changed.')
          const text = await read()
          if (!current()) throw new Error('The terminal input changed.')
          return text
        })
        this.output = snapshot.then(() => {}, () => {})
        return snapshot
      },
      mode: async (read: () => Promise<unknown>) => {
        sampled = undefined
        const attachment = this.session.pendingAttachment
        if (attachment) await attachment
        if (!current()) throw new Error('The terminal input changed.')
        const output = this.output
        const value = await this.checkedMode(epoch, revision, read)
        if (!current()) return null
        if (output !== this.output) throw new Error('Terminal output changed. Try again.')
        sampled = output
        return value
      },
      insert: (data: string) => {
        if (epoch === null || !current()) throw new Error('The terminal input changed.')
        if (sampled !== this.output) throw new Error('Terminal output changed. Try again.')
        return this.enqueueInsertion(epoch, async () => {
          // A previous write can still be awaiting its acknowledgement.
          if (sampled !== this.output) throw new Error('Terminal output changed. Try again.')
          await this.session.write(encodeUtf8(data), epoch, 'confirmed')
        })
      },
    }
  }

  // Keyboard paste occupies one position in the input queue. Unlike menu
  // paste, keys typed immediately afterwards should follow it, not cancel it.
  private async paste(text: string, epoch: symbol) {
    const current = () => !this.disposed && !this.exited && this.inputEpoch === epoch
    if (!current()) return
    const attachment = this.session.pendingAttachment
    if (attachment) await attachment
    if (!current()) return
    const output = this.output
    await output
    if (!current()) return
    const bracketed = await this.events.pasteMode?.()
    if (!current()) return
    if (typeof bracketed !== 'boolean') throw new Error('Could not read terminal paste mode.')
    if (output !== this.output) throw new Error('Terminal output changed. Try pasting again.')
    await this.session.write(encodeUtf8(terminalPaste(text, bracketed)), epoch, 'confirmed')
    if (current()) this.events.pasted?.()
  }

  private cancelInput(epoch: symbol) {
    if (this.inputEpoch !== epoch) return
    this.session.invalidateInput(epoch)
    this.checkout.invalidate()
  }

  private enqueueInsertion(epoch: symbol, insert: () => Promise<void>) {
    this.inputRevision++
    const active = () => !this.disposed && !this.exited && this.inputEpoch === epoch
    const result = this.operations.then(async () => {
      if (!active()) return false
      try {
        await insert()
        return active()
      } catch (cause) {
        if (!active()) return false
        this.cancelInput(epoch)
        throw cause
      }
    })
    // The caller owns the error display. Keep the queue usable for fresh input.
    this.operations = result.then(() => {}, () => {})
    return result
  }

  // A restored or interrupted connection can have missed shell markers.
  // Count even queued input so moving a task cannot erase an unfinished line.
  get canFollowWorkspace() {
    return this.pristine && this.session.attached && this.ready && !this.disposed && !this.exited &&
      this.inputRevision === 0 && this.inputEpoch !== null
  }

  get inputEpoch() {
    return this.session.inputEpoch
  }

  receive(value: unknown, epoch = this.inputEpoch): void {
    if (this.disposed || !value || typeof value !== 'object') return
    const message = value as Record<string, unknown>
    // Reading a WKScriptMessage can finish on a different connection. Keep
    // renderer lifecycle messages, but never dispatch an old task gesture.
    if (
      (message.type === 'shortcut' || message.type === 'escape' || message.type === 'openServer') &&
      epoch !== this.inputEpoch
    ) return
    if (message.type === 'openServer') {
      if (epoch !== null) this.events.openServer?.(message.inTab === true)
      return
    }
    if (
      message.type === 'escape' &&
      (message.action === 'arm' || message.action === 'clear' || message.action === 'hide')
    ) {
      if (
        message.action !== 'hide' &&
        (typeof message.deadline !== 'number' || !Number.isFinite(message.deadline))
      )
        return
      this.events.escape?.(
        message.action,
        message.action !== 'hide' ? (message.deadline as number) : undefined,
      )
      return
    }
    if (message.type === 'focus' && typeof message.focused === 'boolean') {
      this.events.focus?.(message.focused)
      return
    }
    if (
      message.type === 'shortcut' &&
      (isWorkspaceShortcut(message.shortcut) ||
        message.shortcut === 'close' ||
        message.shortcut === 'close-docked' ||
        message.shortcut === 'cycle' ||
        message.shortcut === 'maximize' ||
        message.shortcut === 'split' ||
        message.shortcut === 'split-down' ||
        message.shortcut === 'new' ||
        message.shortcut === 'stop-task' ||
        message.shortcut === 'focus' ||
        message.shortcut === 'finder' ||
        message.shortcut === 'palette')
    ) {
      this.events.shortcut?.(message.shortcut)
      return
    }
    if (message.type === 'error' && typeof message.message === 'string') {
      this.events.error(message.message)
      return
    }
    if (message.type === 'title' && typeof message.title === 'string') {
      this.events.title(message.title)
      return
    }
    if (message.type === 'ready' && !this.ready && this.validSize(message)) {
      this.ready = true
      this.events.started?.()
      this.enqueue(() => {
        this.events.starting?.()
        return this.session.open(message.cols as number, message.rows as number)
      })
    } else if (this.ready && message.type === 'paste' && typeof message.data === 'string') {
      const text = message.data
      if (!text || epoch === null || epoch !== this.inputEpoch) return
      void this.enqueueInsertion(epoch, () => this.paste(text, epoch)).catch(cause => this.fail(cause))
    } else if (
      this.ready &&
      (message.type === 'input' || message.type === 'mouse') &&
      typeof message.data === 'string'
    ) {
      if (epoch === null || epoch !== this.inputEpoch) return
      // Mouse coordinates in X10 mode are single bytes, including 128..255.
      const data = message.type === 'mouse'
        ? Uint8Array.from(message.data, (byte) => byte.charCodeAt(0))
        : encodeUtf8(message.data)
      // Keep keystrokes fire-and-forget, but a failed socket send must
      // discard the rest of the queued command, especially Enter.
      void this.enqueueInsertion(epoch, () => this.session.write(data, epoch)).catch(cause => this.fail(cause))
    } else if (this.ready && message.type === 'resize' && this.validSize(message)) {
      this.enqueue(() => this.session.resize(message.cols as number, message.rows as number))
    }
  }

  async close(): Promise<void> {
    if (this.disposed && !this.closeRequested) return
    if (!this.disposed) this.checkout.invalidate()
    this.disposed = true
    this.closeRequested = true
    await this.session.close()
  }

  detach(): void {
    if (this.disposed) return
    this.checkout.invalidate()
    this.disposed = true
    this.session.detach()
  }

  private validSize(message: Record<string, unknown>): boolean {
    return (
      typeof message.cols === 'number' &&
      Number.isFinite(message.cols) &&
      typeof message.rows === 'number' &&
      Number.isFinite(message.rows)
    )
  }

  private queueNotice(notify: () => void): void {
    this.output = this.output
      .then(() => {
        if (!this.disposed) notify()
      })
      .catch((cause) => this.fail(cause))
  }

  private enqueue(action: () => Promise<void>): void {
    this.operations = this.operations.then(async () => {
      if (this.disposed) return
      const epoch = this.inputEpoch
      try {
        await action()
      } catch (cause) {
        // The reconnect claim reports its own outcome. A late failure on
        // the old socket must not replace it or leave a healthy pane in error.
        if (epoch === this.inputEpoch) this.fail(cause)
      }
    })
  }

  private fail(cause: unknown): void {
    if (!this.disposed)
      this.events.error(cause instanceof Error ? cause.message : 'Terminal failed.')
  }
}
