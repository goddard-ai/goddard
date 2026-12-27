export type LinkPreferences = { modifier: 'cmd_or_ctrl' | 'alt'; openInMouseMode: boolean }
export function ownsTerminalClick(
  prefs: LinkPreferences,
  event: Pick<MouseEvent, 'altKey' | 'metaKey' | 'shiftKey'>,
  tracking: boolean,
) {
  const pressed = prefs.modifier === 'alt' ? event.altKey : event.metaKey
  return pressed && (!tracking || event.shiftKey || prefs.openInMouseMode)
}

// Match the desktop's URL hints and slash-containing paths. Keep ordinary
// dotted words out of the Finder gesture.
const prefix =
  /(?:ipfs:|ipns:|magnet:|mailto:|gemini:\/\/|gopher:\/\/|https?:\/\/|news:|file:|git:\/\/|ssh:|ftp:\/\/|\/|[A-Za-z0-9._@%+~-]+\/)/iy
const separator = /[\x00-\x1f\x7f-\x9f<>"\s{}|^⟨⟩\x60\\]/
const trailing = /[.,:;?!(\[']/
export function terminalLinks(text: string) {
  const links: { value: string; start: number; end: number }[] = []
  let i = 0
  while (i < text.length) {
    prefix.lastIndex = i
    const match = prefix.exec(text)
    if (!match) {
      // Skip a whole failed path component rather than re-scanning its suffixes.
      i++
      while (
        i < text.length &&
        /[A-Za-z0-9._@%+~-]/.test(text[i - 1]!) &&
        /[A-Za-z0-9._@%+~-]/.test(text[i]!)
      )
        i++
      continue
    }
    const start = i
    i = prefix.lastIndex
    const content = i
    let round = 0,
      square = 0
    while (i < text.length) {
      const ch = text[i]!
      if (separator.test(ch)) break
      if (ch === '(') round++
      if (ch === '[') square++
      if (ch === ')' && --round < 0) break
      if (ch === ']' && --square < 0) break
      i++
    }
    let end = i
    while (end > start && trailing.test(text[end - 1]!)) end--
    if (end > content) links.push({ value: text.slice(start, end), start, end })
  }
  return links
}

// Only build DOM ranges for links intersecting the row under the pointer.
export function rowLinks(lines: readonly string[], index: number, local: boolean) {
  const left = lines.slice(0, index).reduce((n, line) => n + line.length, 0)
  const right = left + lines[index]!.length
  function point(offset: number, start: boolean) {
    let row = 0
    while (
      row + 1 < lines.length &&
      (start ? offset >= lines[row]!.length : offset > lines[row]!.length)
    )
      offset -= lines[row++]!.length
    return { row, offset }
  }
  return terminalLinks(lines.join('')).flatMap((link) => {
    if (
      link.end <= left ||
      link.start >= right ||
      (!local && terminalLinkTarget(link.value)?.kind !== 'url')
    )
      return []
    return [{ value: link.value, start: point(link.start, true), end: point(link.end, false) }]
  })
}

export function terminalUri(value: string) {
  if (!value || value.length > 32768 || /[\x00-\x1f\x7f-\x9f]/.test(value)) return
  try {
    const url = new URL(value)
    if (url.protocol !== 'file:') {
      if (
        !/^(?:ipfs|ipns|magnet|mailto|gemini|gopher|https?|news|git|ssh|ftp):$/.test(url.protocol)
      )
        return
      return { kind: 'url' as const, url: url.href }
    }
    if (url.hostname && url.hostname !== 'localhost') return
    const path = decodeURIComponent(url.pathname)
    if (path.startsWith('/') && !/[\x00-\x1f\x7f-\x9f]/.test(path))
      return { kind: 'file' as const, path }
  } catch {
    return
  }
}

export function terminalLinkTarget(
  value: string,
  local?: { cwd: string; home: string; exists(path: string): boolean },
) {
  if (!value || value.length > 32768 || /[\x00-\x1f\x7f-\x9f]/.test(value)) return
  let path: string
  if (/^[A-Za-z][\w+.-]*:/.test(value)) {
    const target = terminalUri(value)
    if (target?.kind !== 'file') return target
    path = target.path
  } else {
    if (!local || !value.includes('/')) return
    if (value.startsWith('~/') && !local.home) return
    if (!value.startsWith('/') && !value.startsWith('~/') && !local.cwd) return
    path = value.startsWith('~/')
      ? local.home + value.slice(1)
      : value.startsWith('/')
        ? value
        : local.cwd + '/' + value
  }
  if (!local || !path.startsWith('/') || /[\x00-\x1f]/.test(path)) return
  // Check the literal path first, then strip a trailing column and line.
  // Bound filesystem probes even if a program prints thousands of :1 suffixes.
  for (let attempt = 0; attempt < 3 && path; attempt++) {
    if (local.exists(path)) return { kind: 'file' as const, path }
    const suffix = /:\d+$/.exec(path)
    if (!suffix) return
    path = path.slice(0, suffix.index)
  }
}
