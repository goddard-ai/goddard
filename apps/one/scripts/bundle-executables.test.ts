import { expect, test } from 'bun:test'
import { chmodSync, mkdtempSync, mkdirSync, readFileSync, rmSync, statSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { bundleExecutables, bundleSandboxRunner } from './bundle-executables'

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
    expect(() => bundleExecutables(target, 'release', bundle)).toThrow('goddard_js_repl')
    expect(() => statSync(join(bundle, 'Contents/MacOS/goddard-daemon'))).toThrow()
    writeFileSync(join(target, 'release', 'goddard_js_repl'), 'repl')
    expect(() => bundleExecutables(target, 'release', bundle)).toThrow('goddard-phonon')
    writeFileSync(join(target, 'release', 'goddard-phonon'), 'phonon')
    const { daemon, agent, host, repl, phonon } = bundleExecutables(target, 'release', bundle)
    expect(phonon).toBe(join(bundle, 'Contents/MacOS/goddard-phonon'))
    expect(readFileSync(phonon, 'utf8')).toBe('phonon')
    expect(statSync(phonon).mode & 0o111).toBe(0o111)
    expect(repl).toBe(join(bundle, 'Contents/Resources/goddard_js_repl'))
    expect(readFileSync(repl, 'utf8')).toBe('repl')
    expect(statSync(repl).mode & 0o111).toBe(0o111)
    expect(host).toBe(join(bundle, 'Contents/MacOS/waku-runtime-host'))
    expect(readFileSync(host, 'utf8')).toBe('host')
    expect(readFileSync(daemon, 'utf8')).toBe('goddard-daemon')
    expect(readFileSync(agent, 'utf8')).toBe('goddard-agent')
    expect(statSync(host).mode & 0o111).toBe(0o111)
  } finally {
    rmSync(root, { recursive: true, force: true })
  }
})

test('the optional sandbox runner is copied to the daemon resource path only when executable', () => {
  const root = mkdtempSync(join(tmpdir(), 'goddard-one-sandbox-'))
  try {
    const bundle = join(root, 'Goddard.app')
    const source = join(root, 'shuru')
    mkdirSync(join(bundle, 'Contents/Resources'), { recursive: true })
    expect(bundleSandboxRunner(source, bundle)).toBeNull()
    writeFileSync(source, 'sandbox fixture')
    chmodSync(source, 0o644)
    expect(bundleSandboxRunner(source, bundle)).toBeNull()
    chmodSync(source, 0o700)
    const destination = bundleSandboxRunner(source, bundle)
    expect(destination).toBe(join(bundle, 'Contents/Resources/shuru'))
    expect(readFileSync(destination!, 'utf8')).toBe('sandbox fixture')
    expect(statSync(destination!).mode & 0o111).toBe(0o111)
    expect(statSync(source).mode & 0o777).toBe(0o700)
  } finally {
    rmSync(root, { recursive: true, force: true })
  }
})
