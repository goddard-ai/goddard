import { expect, test } from 'bun:test'
import { mkdtempSync, readFileSync, rmSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { writeSshResource } from '../scripts/ssh-resource'

test('packages the Rust desktop bootstrap with the desktop package version', () => {
  const root = fileURLToPath(new URL('../../../', import.meta.url))
  const output = mkdtempSync(join(tmpdir(), 'goddard-one-ssh-resource-'))
  try {
    writeSshResource(root, output)
    const resource = JSON.parse(readFileSync(join(output, 'bootstrap.json'), 'utf8')) as {
      version: string
      script: string
    }
    const manifest = Bun.TOML.parse(readFileSync(join(root, 'Cargo.toml'), 'utf8')) as {
      package: { version: string }
    }
    expect(resource.version).toBe(manifest.package.version)
    expect(resource.script).toBe(readFileSync(join(root, 'src/ssh/remote-bootstrap.sh'), 'utf8'))
  } finally {
    rmSync(output, { recursive: true, force: true })
  }
})
