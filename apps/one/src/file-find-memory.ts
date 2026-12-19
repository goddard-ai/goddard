export type FileFindMemory = {
  query: string
  replacement: string
  replaceOpen: boolean
  matchCase: boolean
  wholeWord: boolean
  useRegex: boolean
}

// Search text can contain selected file contents, so it stays in memory and
// is scoped by daemon, workspace, task and privacy state.
const searches = new Map<string, FileFindMemory>()
const limit = 32

export function fileFindMemory(owner: string): FileFindMemory {
  let memory = searches.get(owner)
  if (memory) searches.delete(owner)
  else {
    memory = {
      query: '',
      replacement: '',
      replaceOpen: false,
      matchCase: false,
      wholeWord: false,
      useRegex: false,
    }
  }
  searches.set(owner, memory)
  if (searches.size > limit) searches.delete(searches.keys().next().value!)
  return memory
}
