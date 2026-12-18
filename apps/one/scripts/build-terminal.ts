import { mkdirSync, readFileSync, writeFileSync } from 'node:fs'
import { fileURLToPath } from 'node:url'
import { terminalPalettes } from './terminal-palettes'

const root = fileURLToPath(new URL('../', import.meta.url))
const output = fileURLToPath(new URL('../../../temp/one-terminal', import.meta.url))
mkdirSync(output, { recursive: true })
const result = await Bun.build({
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
const themes = terminalPalettes(readFileSync(`${root}../../crates/waku-ui/src/theme.rs`, 'utf8'))
writeFileSync(
  `${output}/index.html`,
  `<!doctype html><html><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><meta http-equiv="Content-Security-Policy" content="default-src 'none'; script-src 'unsafe-inline' 'wasm-unsafe-eval'; style-src 'unsafe-inline'; connect-src data:; img-src data:; form-action 'none'; base-uri 'none'"><style>html,body,#terminal{width:100%;height:100%;margin:0;overflow:hidden}body{background:#1e1e1e;color:#ddd}${css}</style></head><body><div id="terminal"></div><script type="module">window.terminalPalettes=${JSON.stringify(themes)};window.terminalWasm='data:application/wasm;base64,${wasm.toString('base64')}';${script}</script></body></html>`,
)
