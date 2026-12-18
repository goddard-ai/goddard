import type { WakuClient } from '@waku/client'

function terminalSize(value: number): number {
  if (!Number.isFinite(value)) throw new Error('Terminal dimensions must be finite.')
  return Math.max(1, Math.min(65535, Math.trunc(value)))
}

/** Owns one daemon PTY independently of the terminal renderer. */
export class TerminalSession {
  private disposed = false
  private exited = false
  private unsubscribe: (() => void) | undefined
  private opening: Promise<void> | undefined
  private closing: Promise<void> | undefined

  constructor(
    private readonly client: WakuClient,
    private readonly id: string,
    private readonly owner: string | undefined,
    private readonly cwd: string,
    private readonly events: {
      output: (bytes: Uint8Array) => void
      exit: () => void
      error: (message: string) => void
    },
  ) {}

  open(cols: number, rows: number): Promise<void> {
    if (this.opening) return this.opening
    if (this.disposed) return Promise.reject(new Error('Terminal is closed.'))
    try {
      cols = terminalSize(cols)
      rows = terminalSize(rows)
    } catch (cause) {
      return Promise.reject(cause)
    }
    this.unsubscribe = this.client.subscribe(this.id, this.id, (event) => {
      if (this.disposed) return
      if (event.event.kind === 'terminalOutput') {
        const payload = event.event.payload as { data?: string }
        if (!payload.data) return
        try {
          const raw = atob(payload.data)
          const bytes = new Uint8Array(raw.length)
          for (let i = 0; i < raw.length; i++) bytes[i] = raw.charCodeAt(i)
          this.events.output(bytes)
        } catch {
          this.events.error('Could not decode terminal output.')
        }
      } else if (event.event.kind === 'terminalExited') {
        this.exited = true
        this.events.exit()
      } else if (event.event.kind === 'terminalError') {
        this.events.error(
          typeof event.event.payload === 'string' ? event.event.payload : 'Terminal failed.',
        )
      }
    })
    this.opening = this.client
      .request(
        { type: 'openTerminal', cwd: this.cwd, cols, rows, owner: this.owner },
        this.id,
        this.id,
      )
      .then(() => {})
      .catch((cause) => {
        this.unsubscribe?.()
        this.unsubscribe = undefined
        // The daemon may have opened the PTY before its reply was lost.
        void this.closeRemote().catch(() => {})
        throw cause
      })
    return this.opening
  }

  async write(bytes: Uint8Array): Promise<void> {
    if (this.disposed || this.exited || !this.opening) return
    await this.opening
    if (this.disposed || this.exited) return
    let raw = ''
    for (let i = 0; i < bytes.length; i += 32768)
      raw += String.fromCharCode(...bytes.subarray(i, i + 32768))
    await this.client.notify({ type: 'writeTerminal', data: btoa(raw) }, this.id, this.id)
  }

  async resize(cols: number, rows: number): Promise<void> {
    if (this.disposed || this.exited || !this.opening) return
    await this.opening
    if (this.disposed || this.exited) return
    await this.client.notify(
      {
        type: 'resizeTerminal',
        cols: terminalSize(cols),
        rows: terminalSize(rows),
      },
      this.id,
      this.id,
    )
  }

  async close(): Promise<void> {
    if (this.disposed) {
      if (this.opening) {
        try {
          await this.opening
        } finally {
          await this.closeRemote()
        }
      }
      return
    }
    this.disposed = true
    this.unsubscribe?.()
    this.unsubscribe = undefined
    if (this.opening) {
      try {
        await this.opening
      } finally {
        await this.closeRemote()
      }
    }
  }

  private async closeRemote(): Promise<void> {
    this.closing ??= this.client
      .notify({ type: 'closeTerminal' }, this.id, this.id)
      .catch((cause) => {
        this.closing = undefined
        throw cause
      })
    await this.closing
  }
}
