type FindKey = Pick<KeyboardEvent, 'key' | 'metaKey' | 'altKey' | 'ctrlKey' | 'isComposing'>

/** File-search option shortcuts, shared by the editor and the search bar. */
export function fileFindOptionShortcut(event: FindKey): 'case' | 'word' | 'regex' | null {
  if (event.isComposing || !event.metaKey || !event.altKey || event.ctrlKey) return null
  switch (event.key.toLowerCase()) {
    case 'c': return 'case'
    case 'w': return 'word'
    case 'r': return 'regex'
    default: return null
  }
}
