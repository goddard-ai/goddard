import { terminalTailLimit } from './terminal-replay'

export type TerminalTitleEvent =
  | { type: 'title'; title: string }
  | { type: 'cwd'; path: string }
  | { type: 'begin' }
  | { type: 'end'; code: number }
  | { type: 'command-exit'; code: number }

/** Read OSC title reports across PTY chunks without changing the rendered byte stream. */
export class TerminalTitleParser {
  private state: 'text' | 'escape' | 'osc' | 'osc-escape' = 'text'
  private bytes: number[] = []
  private overflow = false

  constructor(private readonly emit: (event: TerminalTitleEvent) => void) {}

  reset(): void {
    this.state = 'text'
    this.bytes = []
    this.overflow = false
  }

  write(bytes: Uint8Array): void {
    for (const byte of bytes) {
      if (this.state === 'text') {
        if (byte === 0x1b) this.state = 'escape'
      } else if (this.state === 'escape') {
        if (byte === 0x5d) {
          this.bytes = []
          this.overflow = false
          this.state = 'osc'
        } else if (byte !== 0x1b) this.state = 'text'
      } else if (this.state === 'osc') {
        if (byte === 0x07) this.finish()
        else if (byte === 0x18 || byte === 0x1a) this.reset()
        else if (byte === 0x1b) this.state = 'osc-escape'
        else this.append(byte)
      } else if (byte === 0x5c) {
        this.finish()
      } else {
        if (byte === 0x18 || byte === 0x1a) {
          this.reset()
          continue
        }
        this.append(0x1b)
        if (byte !== 0x1b) {
          this.append(byte)
          this.state = 'osc'
        }
      }
    }
  }

  // Only carry an incomplete command sentinel between SSH renderers. Never
  // retain ordinary output, titles, paths or shell commands in the dock.
  commandPrefix(): Uint8Array {
    if (this.state === 'escape') return Uint8Array.of(27)
    if (this.state === 'text' || this.overflow || this.bytes.length > 48) return new Uint8Array()
    const value = String.fromCharCode(...this.bytes)
    const possible = ['2;', '0;'].some((channel) =>
      ['goddard-command-exit:', 'waku-command-exit:'].some((marker) => {
        const start = channel + marker
        return (
          start.startsWith(value) ||
          (value.startsWith(start) && /^\s*[+-]?\d{0,10}\s*$/.test(value.slice(start.length)))
        )
      }),
    )
    if (!possible) return new Uint8Array()
    return Uint8Array.of(27, 93, ...this.bytes, ...(this.state === 'osc-escape' ? [27] : []))
  }

  private append(byte: number): void {
    if (this.bytes.length < 8192) this.bytes.push(byte)
    else this.overflow = true
  }

  private finish(): void {
    const title = this.overflow ? '' : new TextDecoder().decode(new Uint8Array(this.bytes))
    this.reset()
    if (!title.startsWith('0;') && !title.startsWith('2;')) return
    const value = title.slice(2)
    const shell = /^(?:goddard|waku)-shell:(.*)$/s.exec(value)?.[1]
    if (shell === 'begin') return this.emit({ type: 'begin' })
    if (shell?.startsWith('cwd:') && shell.length > 4)
      return this.emit({ type: 'cwd', path: shell.slice(4) })
    const ended = /^(?:goddard|waku)-(shell:end|command-exit):\s*([+-]?\d+)\s*$/.exec(value)
    if (ended) {
      const code = Number(ended[2])
      if (Number.isInteger(code) && code >= -2147483648 && code <= 2147483647)
        return this.emit({ type: ended[1] === 'command-exit' ? 'command-exit' : 'end', code })
    }
    this.emit({ type: 'title', title: value })
  }
}

// The daemon drains its tail on each claim. Live output still belongs to
// the next tail, so checkpoint only bytes delivered by the claim itself.
export type CommandClaim = { prefix: Uint8Array; code?: number; reported?: boolean }

export function observeCommandClaim(claim: CommandClaim, bytes: Uint8Array) {
  if (claim.reported || claim.code !== undefined) return
  const parser = new TerminalTitleParser((event) => {
    if (event.type === 'command-exit') claim.code ??= event.code
  })
  // A full window may have dropped bytes between the two fragments.
  if (bytes.length < terminalTailLimit) parser.write(claim.prefix)
  parser.write(bytes)
  claim.prefix = claim.code === undefined ? parser.commandPrefix() : new Uint8Array()
}
