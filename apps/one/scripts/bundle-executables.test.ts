import { expect, test } from 'bun:test'
import { mkdtempSync, mkdirSync, readFileSync, rmSync, statSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { bundleExecutables } from './bundle-executables'

test('bundles the runtime host beside the daemon and rejects incomplete builds', () => {
  const root = mkdtempSync(join(tmpdir(), 'goddard-one-bundle-'))
  try {
    const target = join(root, 'target')
    const bundle = join(root, 'Goddard.app')
    mkdirSync(join(target, 'release'), { recursive: true })
    mkdirSync(join(bundle, 'Contents/MacOS'), { recursive: true })
    mkdirSync(join(bundle, 'Contents/Resources'), { recursive: true })
    for (const name of ['goddard-daemon', 'goddard-agent'])
      writeFileSync(join(target, 'release', name), name)
    expect(() => bundleExecutables(target, 'release', bundle)).toThrow('waku-runtime-host')
    expect(() => statSync(join(bundle, 'Contents/MacOS/goddard-daemon'))).toThrow()
    writeFileSync(join(target, 'release', 'waku-runtime-host'), 'host')
    const [daemon, agent, host] = bundleExecutables(target, 'release', bundle)
    expect(host).toBe(join(bundle, 'Contents/MacOS/waku-runtime-host'))
    expect(readFileSync(host, 'utf8')).toBe('host')
    expect(readFileSync(daemon, 'utf8')).toBe('goddard-daemon')
    expect(readFileSync(agent, 'utf8')).toBe('goddard-agent')
    expect(statSync(host).mode & 0o111).toBe(0o111)
  } finally {
    rmSync(root, { recursive: true, force: true })
  }
})
