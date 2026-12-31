// waku-exec retains the last 256 KiB written since the last channel claim.
// Keep the same bounded byte window, including partial UTF-8 and VT sequences.
export const terminalTailLimit = 256 * 1024
const limit = terminalTailLimit
export class TerminalReplay {
  private bytes = new Uint8Array(0)
  private offset = 0
  private length = 0

  observe(chunk: Uint8Array) {
    if (!chunk.length) return
    if (chunk.length >= limit) {
      this.bytes = chunk.slice(-limit)
      this.offset = 0
      this.length = limit
      return
    }
    if (this.bytes.length < Math.min(limit, this.length + chunk.length)) {
      const next = new Uint8Array(
        Math.min(limit, Math.max(4096, this.bytes.length * 2, this.length + chunk.length)),
      )
      next.set(this.bytes)
      this.bytes = next
    }
    const first = Math.min(chunk.length, this.bytes.length - this.offset)
    this.bytes.set(chunk.subarray(0, first), this.offset)
    if (first < chunk.length) this.bytes.set(chunk.subarray(first))
    this.offset = (this.offset + chunk.length) % limit
    this.length = Math.min(limit, this.length + chunk.length)
  }

  // The claim event precedes the acknowledgement. Later events are live
  // output, so only the first event can contain bytes we already painted.
  consume(tail?: Uint8Array) {
    let reset = false
    let skip = 0
    if (tail?.length && this.length) {
      if (tail.length < this.length) reset = true
      else {
        const start = this.length === limit ? this.offset : 0
        for (let i = 0; i < this.length; i++) {
          if (tail[i] !== this.bytes[(start + i) % limit]) {
            reset = true
            break
          }
        }
        if (!reset) skip = this.length
      }
    }
    this.length = 0
    this.offset = 0
    this.bytes = new Uint8Array(0)
    return { reset, skip }
  }
}
