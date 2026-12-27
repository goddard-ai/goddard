import { mkdtemp, readFile, rm, writeFile } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { parseHtmlWireframe } from '../src/html-wireframe'
import { wireframeRules, wireframeShell } from '../src/html-wireframe-shell'
import { writeWireframeResource } from './wireframe-resource'

const root = fileURLToPath(new URL('../../../', import.meta.url))
const directory = await mkdtemp(join(tmpdir(), 'one-wireframe-'))
try {
  writeWireframeResource(root, directory)
  const assets = JSON.parse(await readFile(join(directory, 'shell.json'), 'utf8'))
  const source = await readFile(
    join(root, 'crates/waku-protocol/tests/fixtures/tasks.wireframe.html'),
    'utf8',
  )
  const document = await parseHtmlWireframe(source)
  // Exercise WebKit protections independently of parser rejection.
  document.untrustedSource = source.replace(
    '</body>',
    `
    <script>parent.authoredScriptRan=true</script>
    <img src="probe://blocked/image">
    <style>aside { background-image:url("probe://blocked/css") }</style>
    <a id="external" href="probe://blocked/link">Link</a>
    <a id="download" href="probe://blocked/download" download>Download</a>
    <input id="mock-input"></body>`,
  )
  const html = wireframeShell(assets, document, 'test', { '--wf-text': 'rgb(11, 22, 33)' })
  const input = join(directory, 'preview.html')
  await writeFile(input, html)
  const child = Bun.spawn(
    ['swift', join(import.meta.dir, 'smoke-wireframe.swift'), input, wireframeRules],
    { stdout: 'inherit', stderr: 'inherit' },
  )
  if (await child.exited) throw new Error('Offscreen wireframe check failed')
} finally {
  await rm(directory, { recursive: true, force: true })
}
