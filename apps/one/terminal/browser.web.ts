import { WTerm } from '@wterm/dom'
import { GhosttyCore } from '@wterm/ghostty'
import '@wterm/dom/css'
import { shellControlKey } from './control-keys'
import {
  activeTerminalPalette,
  terminalPaletteSequence,
  type TerminalPalette,
  type TerminalTheme,
} from './palette'

declare global {
  interface Window {
    webkit: { messageHandlers: { terminal: { postMessage(value: unknown): void } } }
    terminalWrite?: (base64: string) => void
    terminalFocus?: () => void
    terminalReset?: () => void
    terminalWasm: string
    terminalFont?: { family: string | null; size: number }
    terminalTheme?: TerminalTheme | null
    terminalPalettes: Record<string, TerminalPalette>
  }
}

const send = (value: unknown) => window.webkit.messageHandlers.terminal.postMessage(value)
const container = document.querySelector<HTMLElement>('#terminal')!
document.addEventListener('focusin', () => send({ type: 'focus', focused: true }))
document.addEventListener('focusout', () => send({ type: 'focus', focused: false }))
document.addEventListener(
  'keydown',
  (event) => {
    const control = shellControlKey(event)
    if (control) {
      event.preventDefault()
      event.stopImmediatePropagation()
      send({ type: 'input', data: control })
      return
    }
    if (!event.metaKey || event.ctrlKey || event.altKey || event.isComposing) return
    const key = event.key.toLowerCase()
    const shortcut =
      event.shiftKey && key === 't'
        ? 'cycle'
        : !event.shiftKey && key === 'w'
          ? 'close'
          : !event.shiftKey && key === 'j'
            ? 'focus'
            : null
    if (!shortcut) return
    event.preventDefault()
    event.stopPropagation()
    send({ type: 'shortcut', shortcut })
  },
  true,
)

void (async () => {
  try {
    const core = await GhosttyCore.load({
      wasmPath: window.terminalWasm,
    })
    const terminal = new WTerm(container, {
      core,
      autoResize: true,
      cursorBlink: true,
      onData: (data) => send({ type: 'input', data }),
      onResize: (cols, rows) => {
        if (cols > 0 && rows > 0) send({ type: 'resize', cols, rows })
      },
      onTitle: (title) => send({ type: 'title', title }),
    })
    if (window.terminalFont) {
      const { family, size } = window.terminalFont
      container.style.setProperty('--term-font-size', `${size}px`)
      container.style.setProperty('--term-row-height', `${(size * 18) / 12.5}px`)
      if (family)
        container.style.setProperty('--term-font-family', `${JSON.stringify(family)}, monospace`)
    }
    const theme = window.terminalTheme ?? { mode: 'system', light: 'light', dark: 'dark' }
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
    applyPalette()
    if (theme.mode === 'system') systemAppearance.addEventListener('change', applyPalette)
    window.terminalFocus = () => terminal.focus()
    window.terminalReset = () => {
      terminal.write('\x1bc')
      applyPalette()
    }
    window.terminalWrite = (base64) => {
      const binary = atob(base64)
      const bytes = new Uint8Array(binary.length)
      for (let i = 0; i < binary.length; i++) bytes[i] = binary.charCodeAt(i)
      terminal.write(bytes)
    }
    send({ type: 'ready', cols: terminal.cols, rows: terminal.rows })
  } catch (cause) {
    send({
      type: 'error',
      message: cause instanceof Error ? cause.message : 'Terminal could not start.',
    })
  }
})()
