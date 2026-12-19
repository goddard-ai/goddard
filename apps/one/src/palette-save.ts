type Composer = { focused: () => boolean; saveIfPopulated: () => boolean }
const composers = new Set<Composer>()
const previews = new Set<() => void>()

export function registerSaveComposer(composer: Composer) {
  composers.add(composer)
  return () => {
    composers.delete(composer)
  }
}

export function registerSavePreview(save: () => void) {
  previews.add(save)
  return () => {
    previews.delete(save)
  }
}

// The focused composer owns Save even when a file remains open behind it.
export function routeSaveShortcut(openSync: () => void) {
  for (const composer of composers) {
    if (!composer.focused()) continue
    if (!composer.saveIfPopulated()) openSync()
    return
  }
  if (!previews.size) return openSync()
  // Never choose an arbitrary editor while switching between mounted surfaces.
  if (previews.size === 1) previews.forEach((save) => save())
}
