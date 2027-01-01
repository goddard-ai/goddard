import { TerminalReplay } from './terminal-replay'
import { WakuRpcError, type CustomCommand, type WakuClient } from '@waku/client'

function terminalSize(value: number): number {
  if (!Number.isFinite(value)) throw new Error('Terminal dimensions must be finite.')
  return Math.max(1, Math.min(65535, Math.trunc(value)))
}

// Keep daemon errors in wire order with output. Only the first byte frame
// can be the retained tail, even if an unrelated request error arrives first.
type ReplayFrame = Uint8Array | string

/** Owns one daemon PTY independently of the terminal renderer. */
export class TerminalSession {
  private disposed = false
  private exited = false
  private unsubscribe: (() => void) | undefined
  private opening: Promise<void> | undefined
  private closing: Promise<void> | undefined
  private unsubscribeConnection: (() => void) | undefined
  private awaitingTail = false
  // A reconnect can still be the first successful lookup of a saved shell.
  // Once the PTY responds, losing it means exit, never a replacement.
  private restorePending = false
  private disconnected = false
  private claimError?: string
  // SSH reconnect can replace the entire client and renderer for the same
  // daemon PTY. A session-local counter would reuse the old input token.
  private connectionEpoch = Symbol()
  private inputToken = Symbol()
  private attachedEpoch?: symbol
  private size = { cols: 80, rows: 24 }
  private readonly replay = new TerminalReplay()
  private replayBuffer: ReplayFrame[] | undefined

  constructor(
    private readonly client: WakuClient,
    private readonly id: string,
    private readonly owner: string | undefined,
    private readonly cwd: string,
    private readonly events: {
      output: (bytes: Uint8Array, replay: boolean) => void
      drained?: (bytes: Uint8Array) => void
      reattached?: () => void
      commandStarted?: () => void
      commandStartFailed?: () => void
      exit: () => void
      error: (message: string) => void
      recovered?: (message: string) => void
      missingOnRestore?: () => void
      disconnected?: () => void
      reset?: () => Promise<void>
    },
    private readonly resume = false,
    private readonly command?: CustomCommand,
  ) {
    // WebKit can queue input while history is still restoring. Track connection
    // changes immediately, but never claim a PTY until open has been requested.
    if (typeof this.client.subscribeConnectionState === 'function') {
      this.unsubscribeConnection = this.client.subscribeConnectionState((state) => {
        if (this.disposed) return
        if (this.exited) {
          if (state === 'disconnected' && this.replayBuffer) {
            this.resetConnection()
            this.flushReplay()
          }
          return
        }
        if (state === 'disconnected') {
          this.disconnected = true
          this.resetConnection()
          if (!this.opening) return
          this.awaitingTail = false
          // A lost acknowledgement does not undo a daemon tail drain.
          // Finish this batch before a second claim can supply its own tail.
          this.flushReplay()
          this.events.disconnected?.()
        }
        if (state === 'connected' && this.disconnected) {
          this.disconnected = false
          if (!this.opening) return
          const epoch = this.connectionEpoch
          this.opening = this.reattach().catch((cause) => {
            if (
              this.disposed ||
              this.connectionEpoch !== epoch ||
              this.handleMissingTerminal(cause)
            )
              return
            this.claimError = cause instanceof Error ? cause.message : 'Terminal reconnect failed.'
            this.events.error(this.claimError)
            throw cause
          })
          void this.opening.catch(() => {})
        }
      })
    }
  }

  open(cols: number, rows: number): Promise<void> {
    if (this.opening) return this.opening
    if (this.disposed) return Promise.reject(new Error('Terminal is closed.'))
    try {
      cols = terminalSize(cols)
      rows = terminalSize(rows)
    } catch (cause) {
      return Promise.reject(cause)
    }
    this.size = { cols, rows }
    this.awaitingTail = this.resume
    this.restorePending = this.resume && !this.command
    this.unsubscribe = this.client.subscribe(this.id, this.id, (event) => {
      if (this.disposed || this.exited) return
      if (event.event.kind === 'terminalOutput') {
        const payload = event.event.payload as { data?: string }
        if (!payload.data) return
        try {
          const raw = atob(payload.data)
          const bytes = new Uint8Array(raw.length)
          for (let i = 0; i < raw.length; i++) bytes[i] = raw.charCodeAt(i)
          this.restorePending = false
          const replay = this.awaitingTail
          if (replay) {
            this.awaitingTail = false
            this.events.drained?.(bytes)
          }
          if (this.replayBuffer) this.replayBuffer.push(bytes)
          else this.deliverOutput(bytes, replay)
        } catch {
          this.events.error('Could not decode terminal output.')
        }
      } else if (event.event.kind === 'terminalExited') {
        // Stop input immediately, but the final bytes can still be waiting
        // for a reconnect acknowledgement or renderer reset.
        this.exited = true
        if (!this.replayBuffer) this.events.exit()
      } else if (event.event.kind === 'terminalError') {
        const message = typeof event.event.payload === 'string' ? event.event.payload : 'Terminal failed.'
        if (this.replayBuffer) this.replayBuffer.push(message)
        else this.events.error(message)
      }
    })
    const openingEpoch = this.connectionEpoch
    this.opening = this.client
      .request(
        this.resume
          ? { type: 'resizeTerminal', cols, rows }
          : this.command
            ? { type: 'openCommandTerminal', cwd: this.cwd, cols, rows, owner: this.owner, command: this.command }
            : { type: 'openTerminal', cwd: this.cwd, cols, rows, owner: this.owner },
        this.id,
        this.id,
      )
      .then((response) => {
        if (this.awaitingTail && openingEpoch === this.connectionEpoch) {
          this.awaitingTail = false
        }
        if (response.type !== 'ack')
          throw new Error(
            this.resume
              ? 'The daemon did not confirm terminal reconnection.'
              : 'The daemon did not confirm terminal startup.',
          )
        this.restorePending = false
        if (openingEpoch === this.connectionEpoch) {
          this.attachedEpoch = openingEpoch
          if (this.resume && !this.disposed) this.events.reattached?.()
        }
        if (!this.resume && this.command && !this.disposed) this.events.commandStarted?.()
      })
      .catch((cause) => {
        if (this.disposed) throw cause
        if (this.client.connected === false || this.connectionEpoch !== openingEpoch) throw cause
        if (this.resume) {
          if (this.handleMissingTerminal(cause)) return
          this.claimError = cause instanceof Error ? cause.message : 'Terminal failed.'
          // A lost restore reply can still be followed by the drained tail
          // and live output. Keep listening through the next connection.
          throw cause
        }
        if (this.command) this.events.commandStartFailed?.()
        // Cleanup owns this failed startup. Never reclaim it on reconnect.
        this.unsubscribeAll()
        void this.closeRemote().catch(() => {})
        throw cause
      })
    return this.opening
  }

  get attached() {
    return this.attachedEpoch === this.connectionEpoch
  }

  // The socket can accept input before the daemon has delivered the retained
  // PTY tail. Screen-dependent actions must let that replay reach the renderer.
  get pendingAttachment() {
    if (this.attached) return
    // The bridge queues open on the same turn it receives renderer readiness.
    return this.opening ?? Promise.resolve().then(() => this.opening)
  }

  private resetConnection() {
    this.connectionEpoch = Symbol()
    this.inputToken = Symbol()
  }

  // A failed input write invalidates queued keys (including Enter) without
  // disturbing the PTY claim or forcing another replay.
  invalidateInput(epoch: symbol) {
    if (this.inputEpoch === epoch) this.inputToken = Symbol()
  }

  // Capture at keypress time, before the bridge queues the write. A new
  // connection must never inherit input intended for the old screen.
  get inputEpoch(): symbol | null {
    return this.disconnected || this.client.connected === false ? null : this.inputToken
  }

  async write(
    bytes: Uint8Array,
    epoch = this.inputEpoch,
    delivery: 'notify' | 'confirmed' = 'notify',
  ): Promise<void> {
    if (this.disposed || this.exited || !this.opening) return
    if (epoch === null || epoch !== this.inputEpoch) return
    await this.opening
    if (this.disposed || this.exited || epoch !== this.inputEpoch) return
    let raw = ''
    for (let i = 0; i < bytes.length; i += 32768)
      raw += String.fromCharCode(...bytes.subarray(i, i + 32768))
    const command = { type: 'writeTerminal', data: btoa(raw) } as const
    if (delivery === 'notify') return this.client.notify(command, this.id, this.id)
    // A socket send can succeed even when the daemon rejects the PTY write.
    // Wait before releasing a dependent Enter. Never retry an ambiguous write.
    const response = await this.client.request(command, this.id, this.id, { timeoutMs: 5000 })
    if (response.type !== 'ack') throw new Error('The daemon did not confirm terminal input.')
  }

  async resize(cols: number, rows: number): Promise<void> {
    if (this.disposed || this.exited || !this.opening) return
    this.size = { cols: terminalSize(cols), rows: terminalSize(rows) }
    const epoch = this.inputEpoch
    if (epoch === null) return
    await this.opening
    if (this.disposed || this.exited || epoch !== this.inputEpoch) return
    await this.client.notify(
      {
        type: 'resizeTerminal',
        cols: this.size.cols,
        rows: this.size.rows,
      },
      this.id,
      this.id,
    )
  }

  async close(): Promise<void> {
    this.detach()
    // Startup may have reached the daemon even if its reply was lost.
    // The close acknowledgement determines whether cleanup succeeded.
    if (this.opening) await this.opening.catch(() => {})
    if (this.opening || this.resume) await this.closeRemote()
  }

  detach(): void {
    if (this.disposed) return
    this.disposed = true
    this.unsubscribeAll()
  }

  private unsubscribeAll(): void {
    this.unsubscribeConnection?.()
    this.unsubscribeConnection = undefined
    this.unsubscribe?.()
    this.unsubscribe = undefined
  }

  private handleMissingTerminal(cause: unknown): boolean {
    // The daemon currently has no typed error code for a vanished PTY.
    if (
      !(cause instanceof WakuRpcError) ||
      cause.message !== `daemon terminal ${this.id} is not running`
    )
      return false
    if (!this.exited) {
      this.exited = true
      if (this.restorePending && this.events.missingOnRestore) this.events.missingOnRestore()
      else this.events.exit()
    }
    return true
  }

  private deliverOutput(bytes: Uint8Array, replay: boolean, skip?: number) {
    // The daemon drains its tail even if the request timed out before the
    // first frame arrived. Consume that window once, without resetting an
    // unconfirmed screen. Only subsequent live bytes belong to the next claim.
    if (!replay) this.replay.observe(bytes)
    const unseen = replay ? bytes.subarray(skip ?? this.replay.consume(bytes).skip) : bytes
    if (unseen.length) this.events.output(unseen, replay)
  }

  private flushReplay(skip?: number) {
    const buffer = this.replayBuffer
    this.replayBuffer = undefined
    if (!buffer) return
    // Without an acknowledgement keep the screen, but still deduplicate
    // the drained frame and track subsequent live bytes for the next claim.
    let first = true
    for (const frame of buffer) {
      if (typeof frame === 'string') {
        this.events.error(frame)
        continue
      }
      this.deliverOutput(frame, first, skip)
      first = false
    }
    if (this.exited && !this.disposed) this.events.exit()
  }

  private async reattach(): Promise<void> {
    const epoch = this.connectionEpoch
    const buffer: ReplayFrame[] = []
    this.replayBuffer = buffer
    this.awaitingTail = true
    try {
      const response = await this.client.request(
        { type: 'resizeTerminal', ...this.size },
        this.id,
        this.id,
      )
      if (response.type !== 'ack') throw new Error('The daemon could not reconnect the terminal.')
      if (this.disposed || this.connectionEpoch !== epoch) return
      this.awaitingTail = false
      this.restorePending = false
      const { reset, skip } = this.replay.consume(buffer.find((frame) => typeof frame !== 'string'))
      if (reset) await this.events.reset?.()
      if (this.disposed || this.connectionEpoch !== epoch) return
      this.flushReplay(skip)
      this.attachedEpoch = epoch
      this.events.reattached?.()
      if (this.claimError && !this.disposed && !this.exited) {
        this.events.recovered?.(this.claimError)
        this.claimError = undefined
      }
    } catch (cause) {
      if (!this.disposed && this.connectionEpoch === epoch) this.flushReplay()
      throw cause
    }
  }

  private async closeRemote(): Promise<void> {
    this.closing ??= this.client
      .request({ type: 'closeTerminal' }, this.id, this.id, { timeoutMs: 5000 })
      .then((response) => {
        if (response.type !== 'ack') throw new Error('The daemon did not confirm terminal closure.')
      })
      .catch((cause) => {
        this.closing = undefined
        throw cause
      })
    await this.closing
  }
}
