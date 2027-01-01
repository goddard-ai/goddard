import { fontStack, defaultFamilies } from '../src/font-stack'
import { installTerminalMouse } from './mouse.web'
import { installTerminalLinks } from "./links.web"
import { availableBindings, type ShortcutAvailability } from '../src/terminal-shortcuts'
import { terminalGridMatcher, terminalGridBindings } from '../src/terminal-find-shortcuts'
import { ServerDetector } from '../src/terminal-localhost'
import { isFontAction } from '../src/desktop-font'
import { installTerminalFind } from './find.web'
import { WTerm } from '@wterm/dom'
import { GhosttyCore } from '@wterm/ghostty'
import '@wterm/dom/css'
import { shellControlKey } from './control-keys'
import { savedLines, boundedText } from '../src/terminal-scrollback-snapshot'
import { commandMode, commandModeMonitor } from './command-mode'
import { commandContext } from './command-context'
import { commandTail, historyBytes, terminalScrollback } from './scrollback'
import { scrollbackWindow } from './scrollback-window'
import { clearScrollbackSequence } from './clear-scrollback'
import { createTerminalEscape } from './escape'
import {
  activeTerminalPalette,
  terminalPaletteSequence,
  type TerminalPalette,
  type TerminalTheme,
} from './palette'

declare global {
  interface Window {
    webkit: { messageHandlers: { terminal: { postMessage(value: unknown): void } } }
    terminalFind?: (text: string, step?: number) => void
    terminalSelectAll?: () => void
    terminalPreparePaste?: () => boolean
    terminalInserted?: (paste: boolean) => void
    terminalMode?: () => string
    terminalWatchCommandMode?: (watch: number | null) => void
    terminalCommandContext?: () => string
    terminalRestore?: (text: string) => void
    terminalSnapshot?: () => string | null
    terminalScrollback?: () => string
    terminalCommandTail?: () => string
    terminalWrite?: (base64: string, local?: boolean) => void
    terminalFocus?: () => void
    terminalConfigureEscape?: (docked: boolean, running: boolean, deadline: number, taskOwned: boolean, groupBusy?: boolean, floating?: boolean) => void
    terminalReset?: () => void
    terminalWasm: string
    terminalSetFont?: (size: number, family: string) => void
    terminalFont?: { family: string | null; size: number }
    terminalAvailableShortcuts?: (scope: ShortcutAvailability) => void
    terminalShortcuts?: ReturnType<typeof terminalGridBindings> | null
    terminalTheme?: TerminalTheme | null
    terminalSetTheme?: (next: TerminalTheme) => void
    terminalPalettes: Record<string, TerminalPalette>
  }
}

const send = (value: unknown) => window.webkit.messageHandlers.terminal.postMessage(value)
const escape = createTerminalEscape()
let taskOwned = false
let dockedTerminal = false
let floatingTerminal = false
let escapeTimer: ReturnType<typeof setTimeout> | undefined
function scheduleEscapeExpiry(deadline: number) {
  if (escapeTimer !== undefined) clearTimeout(escapeTimer)
  escapeTimer = undefined
  if (!deadline) return
  escapeTimer = setTimeout(
    () => {
      if (escape.expire(Date.now())) send({ type: 'escape', action: 'clear', deadline })
      escapeTimer = undefined
    },
    Math.max(0, deadline - Date.now()),
  )
}
window.terminalConfigureEscape = (docked, running, deadline, owned, groupBusy = running, floating = docked) => {
  if (dockedTerminal !== docked || floatingTerminal !== floating) shortcuts.reset()
  floatingTerminal = floating
  dockedTerminal = docked
  taskOwned = owned
  escape.configure(docked, running, deadline, groupBusy)
  scheduleEscapeExpiry(escape.deadline())
  if (deadline && (!docked || !groupBusy)) send({ type: 'escape', action: 'clear', deadline })
}
const container = document.querySelector<HTMLElement>('#terminal')!
let clearScrollback: (() => void) | undefined
let selecting = false
window.addEventListener('mousedown', (event) => {
  selecting =
    event.isTrusted &&
    event.button === 0 &&
    !event.defaultPrevented &&
    event.target instanceof Element &&
    !!event.target.closest('.term-grid')
})
const gridBindings = window.terminalShortcuts ?? terminalGridBindings()
const shortcuts = terminalGridMatcher(availableBindings(gridBindings, { inbox: false, projects: false, issue: false }))
window.terminalAvailableShortcuts = (scope) => {
  shortcuts.updateBindings(availableBindings(gridBindings, scope))
}
let findQuery = ''
window.addEventListener('blur', () => {
  shortcuts.reset()
  selecting = false
})
window.addEventListener('mouseup', (event) => {
  if (!selecting || !event.isTrusted || event.button !== 0) return
  selecting = false
  const text = selectedOutput()
  if (text) send({ type: 'copySelection', text })
})

function selectedOutput() {
  const grid = container.querySelector('.term-grid')
  const selection = window.getSelection()
  if (
    !selection ||
    selection.isCollapsed ||
    !grid?.contains(selection.anchorNode) ||
    !grid.contains(selection.focusNode)
  )
    return ''
  return selection.toString()
}

window.terminalSelectAll = () => {
  // Exclude the hidden input used for composition and clipboard events.
  const grid = container.querySelector('.term-grid')
  if (grid) window.getSelection()?.selectAllChildren(grid)
}

function openMenu(x: number, y: number) {
  send({ type: 'terminalMenu', x, y, selection: selectedOutput() })
}

function clearOutputSelection() {
  const selection = window.getSelection()
  if (selection && !selection.isCollapsed && container.contains(selection.anchorNode))
    selection.removeAllRanges()
}

// WTerm's onData also carries automatic replies to terminal queries.
// Keep clipboard text separate from keystrokes and automatic replies. The
// bridge chooses the paste wrapper after any pending PTY replay reaches us.
document.addEventListener('paste', (event) => {
  const text = event.clipboardData?.getData('text/plain')
  if (!text) return
  event.preventDefault()
  event.stopImmediatePropagation()
  send({ type: 'paste', data: text })
}, true)
let composing = false
document.addEventListener('compositionstart', () => {
  composing = true
  shortcuts.reset()
}, true)
document.addEventListener('compositionend', () => {
  composing = false
  clearOutputSelection()
}, true)
document.addEventListener('beforeinput', clearOutputSelection, true)
document.addEventListener('focusin', () => send({ type: 'focus', focused: true }))
document.addEventListener('focusout', () => {
  composing = false
  shortcuts.reset()
  send({ type: 'focus', focused: false })
})
document.addEventListener('keyup', (event) => {
  const shortcut = shortcuts.releasePicker(event) ??
    (shortcuts.releaseAccess(event) ? 'access-release' : shortcuts.release(event) ? 'switch-confirm' : null)
  if (!shortcut) return
  event.preventDefault()
  event.stopImmediatePropagation()
  send({ type: 'shortcut', shortcut })
}, true)
document.addEventListener(
  'keydown',
  (event) => {
    // WebKit can report IME boundary keys outside compositionstart/end.
    // Keep both desktop shortcuts and WTerm's key encoder out of the way,
    // leaving default text input and the final composition event intact.
    if (composing || event.isComposing || event.keyCode === 229) {
      event.stopImmediatePropagation()
      return
    }
    if (shortcuts.switching()) {
      const action = shortcuts.match(event, !!findQuery, dockedTerminal, floatingTerminal)
      event.preventDefault()
      event.stopImmediatePropagation()
      if (action && action !== 'prefix') send({ type: 'shortcut', shortcut: action })
      return
    }
    if (event.isTrusted && !event.ctrlKey && !event.metaKey &&
        !event.altKey && (event.key === 'ContextMenu' || (event.shiftKey && event.key === 'F10'))) {
      event.preventDefault()
      event.stopImmediatePropagation()
      if (!event.repeat) openMenu(window.innerWidth / 2, window.innerHeight / 2)
      return
    }
    const action = shortcuts.match(event, !!findQuery, dockedTerminal, floatingTerminal)
    if (action === 'openServer' || action === 'openServerTab') {
      event.preventDefault()
      event.stopImmediatePropagation()
      send({ type: 'openServer', inTab: action === 'openServerTab' })
      return
    }
    if (taskOwned && event.key === 'Escape' && event.altKey && !event.metaKey &&
        !event.ctrlKey && !event.shiftKey) {
      event.preventDefault()
      event.stopImmediatePropagation()
      if (!event.repeat) send({ type: 'shortcut', shortcut: 'stop-task' })
      return
    }
    const bareEscape = event.key === 'Escape' && !event.metaKey && !event.ctrlKey &&
      !event.altKey && !event.shiftKey && !event.repeat
    if (action === 'dismiss-docked' || (!action && dockedTerminal && !floatingTerminal && bareEscape)) {
      const result = escape.press(Date.now())
      if (result === 'hide') {
        if (escapeTimer !== undefined) clearTimeout(escapeTimer)
        escapeTimer = undefined
        send({ type: 'escape', action: 'hide' })
      } else if (result === 'arm' || result === 'arm-only') {
        const deadline = escape.deadline()
        send({ type: 'escape', action: 'arm', deadline })
        scheduleEscapeExpiry(deadline)
        // An interactive program can use Escape. Never type a custom dismissal chord into it.
        if (result === 'arm' && bareEscape) {
          clearOutputSelection()
          return
        }
      }
      event.preventDefault()
      event.stopImmediatePropagation()
      return
    }
    if (action) {
      event.preventDefault()
      event.stopImmediatePropagation()
      if (isFontAction(action)) send({ type: 'fontSize', action })
      else if (action === 'find') send({ type: 'findOpen' })
      else if (action === 'find-next' || action === 'find-previous')
        window.terminalFind?.(findQuery, action === 'find-next' ? 1 : -1)
      else if (action !== 'prefix') send({ type: 'shortcut', shortcut: action })
      return
    }
    const control = shellControlKey(event)
    if (control) {
      event.preventDefault()
      event.stopImmediatePropagation()
      // Captured keys bypass WTerm's usual scroll-to-bottom input handler.
      container.scrollTop = container.scrollHeight
      clearOutputSelection()
      send({ type: 'input', data: control })
      return
    }
    if (
      !event.metaKey &&
      !['Alt', 'Control', 'Shift', 'CapsLock', 'Meta'].includes(event.key)
    )
      clearOutputSelection()
    if (!event.metaKey || event.ctrlKey || event.altKey) return
    const key = event.key.toLowerCase()
    if (!event.shiftKey && key === 'i') {
      event.preventDefault()
      event.stopImmediatePropagation()
      if (!event.repeat) send({ type: 'commandOpen' })
      return
    }
    if (event.shiftKey && key === 'k') {
      event.preventDefault()
      event.stopImmediatePropagation()
      clearOutputSelection()
      clearScrollback?.()
      return
    }
    if (!event.shiftKey && key === 'a') {
      event.preventDefault()
      event.stopImmediatePropagation()
      window.terminalSelectAll?.()
      return
    }
  },
  true,
)

void (async () => {
  try {
    const core = await GhosttyCore.load({
      wasmPath: window.terminalWasm,
      scrollbackLimit: historyBytes,
    })
    let rebuilding = false
    // Own mouse reports here so WTerm cannot duplicate presses, force a
    // scroll to the bottom on motion, or encode raw X10 bytes as UTF-8.
    const tracking = core.mouseTracking.bind(core)
    const terminal = new WTerm(container, {
      core: Object.assign(core, { scrollbackWindow, mouseTracking: () => 0 as const }),
      autoResize: true,
      cursorBlink: true,
      onData: (data) => send({ type: 'input', data }),
      onResize: (cols, rows) => {
        if (!rebuilding && cols > 0 && rows > 0) send({ type: 'resize', cols, rows })
      },
      onTitle: (title) => send({ type: 'title', title }),
    })
    function applyFont(size: number, family: string) {
      container.style.setProperty('--term-font-size', size + 'px')
      container.style.setProperty('--term-row-height', (size * 18) / 12.5 + 'px')
      container.style.setProperty('--term-font-family', fontStack(family, true))
    }
    // WebKit runs outside the app's font registry. Load the embedded face before
    // the first cell measurement, including when switching back from another face.
    await document.fonts.load('13px "JetBrains Mono"').catch(() => undefined)
    let family = window.terminalFont?.family ?? defaultFamilies.codeFontFamily
    let size = window.terminalFont?.size ?? 12.5
    applyFont(size, family)
    let theme = window.terminalTheme ?? { mode: 'system', light: 'light', dark: 'dark' }
    const systemAppearance = window.matchMedia('(prefers-color-scheme: dark)')
    const applyPalette = () => {
      const palette = activeTerminalPalette(
        window.terminalPalettes,
        theme,
        systemAppearance.matches,
      )
      container.style.setProperty('--term-fg', palette.foreground)
      container.style.setProperty('--term-bg', palette.background)
      container.style.setProperty('--term-cursor', palette.foreground)
      document.body.style.background = palette.background
      palette.ansi.forEach((color, index) =>
        container.style.setProperty(`--term-color-${index}`, color),
      )
      terminal.write(terminalPaletteSequence(palette))
    }
    await terminal.init()
    function measureCell() {
      const row = document.createElement('div')
      row.className = 'term-row'
      row.style.cssText = 'position:absolute;visibility:hidden'
      const probe = document.createElement('span')
      probe.textContent = 'W'
      row.appendChild(probe)
      container.appendChild(row)
      const width = probe.getBoundingClientRect().width
      const height = row.getBoundingClientRect().height
      row.remove()
      return { width, height }
    }
    let cellWidth = measureCell().width
    // WTerm observes container resizes, but a font change leaves its box unchanged.
    window.terminalSetFont = (nextSize, nextFamily) => {
      if (size === nextSize && family === nextFamily) return
      size = nextSize
      family = nextFamily
      applyFont(size, family)
      const { width, height } = measureCell()
      cellWidth = width
      const style = getComputedStyle(container)
      const availableWidth =
        container.clientWidth - parseFloat(style.paddingLeft) - parseFloat(style.paddingRight)
      const availableHeight =
        container.clientHeight - parseFloat(style.paddingTop) - parseFloat(style.paddingBottom)
      if (width <= 0 || height <= 0 || availableWidth <= 0 || availableHeight <= 0) return
      const cols = Math.max(1, Math.floor(availableWidth / width))
      const rows = Math.max(1, Math.floor(availableHeight / height))
      if (cols !== terminal.cols || rows !== terminal.rows) terminal.resize(cols, rows)
    }

    installTerminalLinks(container, () => tracking() !== 0, send)
    const resetMouse = installTerminalMouse(
      container, tracking, core, () => cellWidth, () => terminal.focus(), send,
    )
    document.addEventListener('contextmenu', (event) => {
      if (!event.isTrusted) return
      event.preventDefault()
      event.stopImmediatePropagation()
      if (tracking() && !event.shiftKey) return
      openMenu(event.clientX, event.clientY)
    }, true)
    const find = installTerminalFind(container, send)
    window.terminalFind = (text, step) => {
      findQuery = text
      find(text, step)
    }
    window.terminalPreparePaste = () => core.bracketedPaste()
    window.terminalInserted = (paste) => {
      clearOutputSelection()
      if (paste) container.scrollTop = container.scrollHeight
    }
    const commandModes = commandModeMonitor(core, send)
    window.terminalMode = () => commandMode(core)
    window.terminalWatchCommandMode = commandModes.observe
    const detector = new ServerDetector()
    let watermark = 0
    let scanTimer: number | undefined
    function scanServers(restoring = false) {
      if (core.usingAltScreen()) return
      const total = core.getScrollbackCount() + core.getRows()
      const limit = Math.min(512, Math.max(core.getRows(), total - watermark + 8))
      watermark = total
      const url = detector.scan(terminalScrollback(core, limit), restoring)
      if (url) send({ type: 'server', url })
    }
    window.terminalRestore = (text) => {
      terminal.write(text)
      commandModes.refresh()
      scanServers(true)
    }
    window.terminalSnapshot = () =>
      core.usingAltScreen()
        ? null
        : boundedText(terminalScrollback(core, savedLines).replace(/^\n+|\n+$/g, ''))
    window.terminalCommandContext = () => commandContext(core)
    window.terminalScrollback = () => terminalScrollback(core)
    window.terminalCommandTail = () => commandTail(core)
    clearScrollback = () => {
      const sequence = clearScrollbackSequence(core)
      if (sequence) {
        terminal.write(sequence)
        commandModes.refresh()
        send({ type: 'historyChanged' })
      }
    }
    applyPalette()
    window.terminalSetTheme = (next) => {
      if (theme.mode === next.mode && theme.light === next.light && theme.dark === next.dark) return
      theme = next
      applyPalette()
    }
    systemAppearance.addEventListener('change', () => {
      if (theme.mode === 'system') applyPalette()
    })
    window.terminalFocus = () => terminal.focus()
    window.terminalReset = () => {
      resetMouse()
      // A bare RIS can leave styled rows in Ghostty's recycled pages. Erase
      // both buffers first so replay after reconnect cannot trip UnmarkedStyleRow.
      terminal.write('\x1b[?1049l\x1b[2J\x1b[3J\x1bc')
      commandModes.refresh()
      // WTerm diffs history by row count. Rebuild the grid synchronously so
      // replay in this same frame cannot reuse rows from the old connection.
      rebuilding = true
      try {
        terminal.resize(terminal.cols, terminal.rows)
      } finally {
        rebuilding = false
      }
      applyPalette()
    }
    window.terminalWrite = (base64, local = false) => {
      const binary = atob(base64)
      const bytes = new Uint8Array(binary.length)
      for (let i = 0; i < binary.length; i++) bytes[i] = binary.charCodeAt(i)
      terminal.write(bytes)
      commandModes.refresh()
      if (local && scanTimer === undefined) {
        scanTimer = window.setTimeout(() => {
          scanTimer = undefined
          scanServers()
        }, 100)
      }
    }
    send({ type: 'ready', cols: terminal.cols, rows: terminal.rows })
  } catch (cause) {
    send({
      type: 'error',
      message: cause instanceof Error ? cause.message : 'Terminal could not start.',
    })
  }
})()
