import { mkdirSync, readFileSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'

/** Package the same bootstrap embedded by the existing Rust desktop. */
export function writeSshResource(repository: string, output: string) {
  const manifest = Bun.TOML.parse(readFileSync(join(repository, 'Cargo.toml'), 'utf8')) as {
    package?: { version?: unknown }
  }
  const version = manifest.package?.version
  if (typeof version !== 'string' || !/^[0-9A-Za-z.+-]+$/.test(version))
    throw new Error('The desktop package version is invalid.')
  const script = readFileSync(join(repository, 'src/ssh/remote-bootstrap.sh'), 'utf8')
  if (!script.includes('%VERSION%') || !script.includes('%PROTOCOL%'))
    throw new Error('The SSH bootstrap resource is invalid.')
  mkdirSync(output, { recursive: true })
  writeFileSync(join(output, 'bootstrap.json'), JSON.stringify({ version, script }))
  return version
}
