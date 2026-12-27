import { expect, test } from 'bun:test'
import { existsSync } from 'node:fs'
import { mkdtemp, readFile, readdir, rm, writeFile } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { publishPreview } from './preview-archive'

async function fixture(run: (dir: string, output: string) => Promise<void>) {
  const dir = await mkdtemp(join(tmpdir(), 'one-archive-test-'))
  try {
    await run(dir, join(dir, 'preview.zip'))
  } finally {
    await rm(dir, { recursive: true, force: true })
  }
}

test('only the verified bytes appear at the preview path', () =>
  fixture(async (dir, output) => {
    await publishPreview(output, async (archive) => {
      await writeFile(archive, 'verified')
      expect(existsSync(output)).toBe(false)
    })
    expect(await readFile(output, 'utf8')).toBe('verified')
    expect(await readdir(dir)).toEqual(['preview.zip'])
  }))

test('failed archive verification leaves no artifact or staging files', () =>
  fixture(async (dir, output) => {
    await expect(
      publishPreview(output, async (archive) => {
        await writeFile(archive, 'partial')
        throw new Error('incompatible executable')
      }),
    ).rejects.toThrow('incompatible executable')
    expect(await readdir(dir)).toEqual([])
  }))

test('an existing or concurrently created archive is never overwritten', () =>
  fixture(async (dir, output) => {
    await expect(
      publishPreview(output, async (archive) => {
        await writeFile(archive, 'new')
        await writeFile(output, 'other')
      }),
    ).rejects.toMatchObject({ code: 'EEXIST' })
    await expect(
      publishPreview(output, async () => {
        throw new Error('should not start')
      }),
    ).rejects.toThrow('Choose a new')
    expect(await readFile(output, 'utf8')).toBe('other')
    expect(await readdir(dir)).toEqual(['preview.zip'])
  }))
