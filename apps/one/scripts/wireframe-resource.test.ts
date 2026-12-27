import { test, expect } from 'bun:test'
import { mkdtempSync, rmSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { parseHtmlWireframe } from '../src/html-wireframe'
import { scriptJson, wireframeShell } from '../src/html-wireframe-shell'
import { writeWireframeResource } from './wireframe-resource'

test('packaged wireframe shell keeps authored strings literal and isolated', async () => {
  const root = fileURLToPath(new URL('../../../', import.meta.url))
  const output = mkdtempSync(join(tmpdir(), 'one-shell-'))
  try {
    writeWireframeResource(root, output)
    const assets = await Bun.file(join(output, 'shell.json')).json()
    const source = await Bun.file(
      join(root, 'crates/waku-protocol/tests/fixtures/tasks.wireframe.html'),
    ).text()
    const doc = await parseHtmlWireframe(
      source + '<!-- </script> {{nonce}} {{config}} $& $1 \u2028\u2029 -->',
    )
    const render = () => wireframeShell(assets, doc, 'instance', { '--wf-text': 'black' })
    const html = render()
    expect(html).toContain('sandbox="allow-same-origin"')
    expect(html).not.toContain('allow-scripts')
    expect(html).toContain("default-src 'none'")
    expect(html.match(/<\/script>/g)).toHaveLength(1)
    const nonce = html.match(/<script nonce="([a-f0-9]+)">/)?.[1]
    expect(nonce).toHaveLength(32)
    expect(html).toContain("script-src 'nonce-" + nonce + "'")
    expect(render()).not.toContain(nonce!)
    expect(html).toContain(scriptJson(doc.untrustedSource))
    expect(scriptJson('</script>\u2028\u2029')).toBe('"\\u003c/script>\\u2028\\u2029"')
    expect(html).toContain('window.goddardWireframe =')
    expect(assets.base).toContain('--wf-')
  } finally {
    rmSync(output, { recursive: true, force: true })
  }
})
