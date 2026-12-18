import { WTerm } from '@wterm/dom'
import { GhosttyCore } from '@wterm/ghostty'
import '@wterm/dom/css'

declare global {
  interface Window {
    webkit: { messageHandlers: { terminal: { postMessage(value: unknown): void } } }
    terminalWrite?: (base64: string) => void
  }
}

const send = (value: unknown) => window.webkit.messageHandlers.terminal.postMessage(value)
const container = document.querySelector<HTMLElement>('#terminal')!

void (async () => {
  try {
    const core = await GhosttyCore.load({
      wasmPath: new URL('ghostty-vt.wasm', location.href).href,
    })
    const terminal = new WTerm(container, {
      core,
      autoResize: true,
      cursorBlink: true,
      onData: (data) => send({ type: 'input', data }),
      onResize: (cols, rows) => send({ type: 'resize', cols, rows }),
      onTitle: (title) => send({ type: 'title', title }),
    })
    await terminal.init()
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
