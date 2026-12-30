type Screen = { usingAltScreen(): boolean; bracketedPaste(): boolean }

export function commandMode(screen: Screen) {
  return screen.usingAltScreen() ? 'alternate' : screen.bracketedPaste() ? 'bracketed' : 'plain'
}

// Keep the review hint current without polling WebKit or sending a message
// for each PTY write. The native bridge checks the mode again before insertion.
export function commandModeMonitor(
  screen: Screen,
  send: (message: { type: 'commandMode'; watch: number; bracketed: boolean }) => void,
) {
  let watch: number | null = null
  let previous: boolean | undefined
  function refresh() {
    if (watch === null) return
    const bracketed = commandMode(screen) === 'bracketed'
    if (previous === bracketed) return
    previous = bracketed
    send({ type: 'commandMode', watch, bracketed })
  }
  return {
    refresh,
    observe(id: number | null) {
      watch = id
      previous = undefined
      refresh()
    },
  }
}
