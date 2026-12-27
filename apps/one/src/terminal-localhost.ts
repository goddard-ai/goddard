const host = String.raw`(?:(?:[a-z0-9-]+\.)*localhost|127\.0\.0\.1|0\.0\.0\.0|\[::1\])`
const loopback = new RegExp('^' + host + '$', 'i')
const address = new RegExp(
  String.raw`(?:^|[^a-z0-9_.@/-])((?:https?://${host}(?::\d{1,5})?|${host}:\d{1,5})(?:/[^\s"'<>\x60\\]*)?)(?=$|[\s"'<>),;!\]}]|\.(?!\w))`,
  'gi',
)

export function localServerURL(value: string) {
  if (!/^https?:\/\//i.test(value) || /[\s\\]/.test(value)) return
  try {
    const url = new URL(value)
    if (url.username || url.password || !loopback.test(url.hostname)) return
    if (url.hostname === '0.0.0.0') url.hostname = 'localhost'
    return url.href
  } catch {
    return
  }
}

function rank(url: string) {
  return Number(/^https:\/\/[^/:]+\.localhost[:/]/.test(url))
}

export class ServerDetector {
  private reported = new Set<string>()
  scan(text: string, restoring = false) {
    let best: string | undefined
    for (const match of text.matchAll(address)) {
      let raw = match[1].replace(/[.,;:!?]+$/, '')
      for (const [open, close] of ['()', '[]', '{}']) {
        if (!raw.endsWith(close)) continue
        let excess = raw.split(close).length - raw.split(open).length
        while (excess-- > 0 && raw.endsWith(close)) raw = raw.slice(0, -1)
      }
      raw = raw.replace(/[.,;:!?]+$/, '')
      const url = localServerURL(/^https?:/i.test(raw) ? raw : 'http://' + raw)
      if (!url || this.reported.has(url)) continue
      if (this.reported.size >= 64) this.reported.clear()
      this.reported.add(url)
      if (!best || rank(url) >= rank(best)) best = url
    }
    return restoring ? undefined : best
  }
}

export type ServerNotice = { id: string; url: string }

export function queueServer(queue: ServerNotice[], next: ServerNotice) {
  const existing = queue.find((item) => item.id === next.id)
  if (!existing) return [...queue, next]
  if (existing.url === next.url || rank(existing.url) > rank(next.url)) return queue
  return queue.map((item) => (item === existing ? next : item))
}

export function openServerKey(event: KeyboardEvent) {
  return (
    event.metaKey &&
    event.altKey &&
    !event.shiftKey &&
    !event.ctrlKey &&
    !event.isComposing &&
    event.code === 'KeyO'
  )
}
