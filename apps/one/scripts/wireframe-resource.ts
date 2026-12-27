import { mkdirSync, readFileSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'
import type { WireframeAssets } from '../src/html-wireframe-shell'

// Package the desktop shell directly from the GPUI and protocol sources.
export function writeWireframeResource(repository: string, directory: string) {
  const shell = (file: string) =>
    readFileSync(join(repository, 'src/app/html_wireframe', file), 'utf8')
  const assets: WireframeAssets = {
    template: shell('shell.html')
      .replace('{{css}}', () => shell('shell.css'))
      .replace(
        '{{controller}}',
        () =>
          'window.ipc = { postMessage: body => window.webkit.messageHandlers.wireframe.postMessage(body) };\n' +
          shell('shell.js'),
      ),
    base: readFileSync(
      join(repository, 'crates/waku-protocol/src/wireframe_html/base.css'),
      'utf8',
    ),
  }
  mkdirSync(directory, { recursive: true })
  writeFileSync(join(directory, 'shell.json'), JSON.stringify(assets))
}
