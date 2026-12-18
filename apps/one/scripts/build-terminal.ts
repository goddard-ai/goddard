import { copyFileSync, mkdirSync, writeFileSync } from 'node:fs'
import { fileURLToPath } from 'node:url'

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
copyFileSync(
  fileURLToPath(import.meta.resolve('@wterm/ghostty/ghostty-vt.wasm')),
  `${output}/ghostty-vt.wasm`,
)
writeFileSync(
  `${output}/index.html`,
  '<!doctype html><html><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><link rel="stylesheet" href="terminal.css"><style>html,body,#terminal{width:100%;height:100%;margin:0;overflow:hidden}body{background:#1e1e1e;color:#ddd}</style></head><body><div id="terminal"></div><script type="module" src="terminal.js"></script></body></html>',
)
