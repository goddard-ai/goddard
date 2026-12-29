import { codeFaces } from './bundled-fonts'
import { mkdirSync, readFileSync, writeFileSync } from 'node:fs'
import { fileURLToPath } from 'node:url'
import { terminalPalettes } from './terminal-palettes'

const root = fileURLToPath(new URL('../', import.meta.url))
const output = fileURLToPath(new URL('../../../temp/one-terminal', import.meta.url))
mkdirSync(output, { recursive: true })
// Keep the worker local to the self-contained WebKit document.
const worker = await Bun.build({
  entrypoints: [`${root}terminal/find-worker.web.ts`],
  target: 'browser',
  format: 'iife',
  minify: true,
})
if (!worker.success) throw new AggregateError(worker.logs, 'Could not build terminal search.')
const result = await Bun.build({
  define: { TERMINAL_FIND_WORKER: JSON.stringify(await worker.outputs[0]!.text()) },
  entrypoints: [`${root}terminal/browser.web.ts`],
  outdir: output,
  target: 'browser',
  naming: 'terminal.[ext]',
  minify: true,
})
if (!result.success) throw new AggregateError(result.logs, 'Could not build the terminal renderer.')
// A single document avoids WebKit's file-URL module and fetch restrictions.
const wasm = readFileSync(fileURLToPath(import.meta.resolve('@wterm/ghostty/ghostty-vt.wasm')))
const script = readFileSync(`${output}/terminal.js`, 'utf8').replace(/<\/script/gi, '<\\/script')
const css = readFileSync(`${output}/terminal.css`, 'utf8').replace(/<\/style/gi, '<\\/style')
const faces = codeFaces.map((face) => {
  const data = readFileSync(`${root}../../assets/fonts/JetBrainsMono-${face}.ttf`, 'base64')
  const weight = face.includes('Bold') ? 700 : 400
  const style = face.includes('Italic') ? 'italic' : 'normal'
  return `@font-face{font-family:"JetBrains Mono";font-weight:${weight};font-style:${style};src:url(data:font/ttf;base64,${data}) format("truetype")}`
}).join('')
const themes = terminalPalettes(readFileSync(`${root}../../crates/waku-ui/src/theme.rs`, 'utf8'))
writeFileSync(
  `${output}/index.html`,
  `<!doctype html><html><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><meta http-equiv="Content-Security-Policy" content="default-src 'none'; script-src 'unsafe-inline' 'wasm-unsafe-eval'; worker-src blob:; style-src 'unsafe-inline'; connect-src data:; img-src data:; font-src data:; form-action 'none'; base-uri 'none'"><style>html,body,#terminal{width:100%;height:100%;margin:0;overflow:hidden}body{background:#1e1e1e;color:#ddd}${faces}${css}</style></head><body><div id="terminal"></div><script type="module">window.terminalPalettes=${JSON.stringify(themes)};window.terminalWasm='data:application/wasm;base64,${wasm.toString('base64')}';${script}</script></body></html>`,
)
