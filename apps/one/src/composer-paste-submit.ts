/** Match a configured trailing marker, preferring a phrase over its final word. */
export function markedPaste(text: string, words: string): string | null {
  const trimmed = text.trimEnd()
  const markers = words.split(',').flatMap((entry) => {
    const word = entry.trim()
    const first = Array.from(word)[0]
    if (!first) return []
    const sentence = first.toUpperCase() + word.slice(first.length)
    return [word, sentence, sentence + '.']
  }).sort((a, b) => b.length - a.length)
  for (const marker of markers) {
    if (!trimmed.endsWith(marker)) continue
    const prefix = trimmed.slice(0, -marker.length)
    if (!prefix || /\s$/u.test(prefix)) return prefix.trimEnd()
  }
  return null
}
