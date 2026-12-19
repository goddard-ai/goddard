export function githubRemoteBase(origin: string | null) {
  if (!origin) return null
  const match =
    /^(?:(?:https?|ssh|git):\/\/(?:[^/@\s]+@)?github\.com(?::\d+)?\/|(?:[^/@:\s]+@)?github\.com:)([\w-]+)\/([\w.-]+)\/?$/i.exec(
      origin.trim(),
    )
  if (!match) return null
  const repo = match[2]!.replace(/\.git$/, '')
  if (!repo || repo === '.' || repo === '..') return null
  return 'https://github.com/' + match[1] + '/' + repo
}

export function commitIssueParts(text: string, base: string) {
  const parts: Array<string | { label: string; url: string }> = []
  let start = 0
  for (const match of text.matchAll(/(^|[^\w])#(\d+)(?!\w)/g)) {
    const number = match[2]!.replace(/^0+(?=\d)/, '')
    if (number.length > 20 || (number.length === 20 && number > '18446744073709551615')) continue
    const index = match.index + match[1]!.length
    if (index > start) parts.push(text.slice(start, index))
    parts.push({ label: '#' + match[2], url: base + '/issues/' + number })
    start = match.index + match[0].length
  }
  if (start < text.length) parts.push(text.slice(start))
  return parts
}
