import { expect, test } from 'bun:test'
import type { WakuClient } from '@waku/client'
import {
  fileImageType,
  fitImage,
  imageBounds,
  readFileImage,
  scrollImage,
  watchFileImage,
} from './file-image'

test('worktree image routing matches desktop extensions without treating dotfiles as images', () => {
  const type = (path: string) => fileImageType({ path, source: 'worktree' })
  for (const extension of 'png jpg jpeg webp gif svg bmp tif tiff ico pnm pgm pbm ppm'.split(' '))
    expect(type('assets/example.' + extension.toUpperCase())).not.toBeNull()
  expect(type('assets/file.v2.SvG')).toBe('svg+xml')
  expect(type('dir\\file.JPG')).toBe('jpeg')
  for (const path of [
    '.png',
    'file.png/text',
    'file.png.txt',
    'a.svgz',
    'a.png?x=1',
    'constructor',
  ])
    expect(type(path)).toBeNull()
})

function fixture(result: unknown) {
  const requests: unknown[] = []
  const client = {
    async request({ operation }: { operation: { type: string } }) {
      requests.push(operation)
      return {
        type: 'workspace',
        result:
          operation.type === 'inspectBranchMetadata'
            ? { type: 'branchMetadata', snapshot: { repository: '/host/project' } }
            : result,
      }
    },
  } as unknown as WakuClient
  return { client, requests }
}

test('binary reads use the daemon checkout or the explicit finder root and keep base64 intact', async () => {
  const { client, requests } = fixture({ type: 'file', data: 'AP+A' })
  const target = { path: 'assets/test.webp', source: 'worktree' } as const
  const cwd = '/host/project/nested'
  expect(await readFileImage(client, cwd, target)).toEqual({
    root: '/host/project',
    source: 'data:image/webp;base64,AP+A',
  })
  await readFileImage(client, cwd, { ...target, root: cwd })
  expect(requests).toEqual([
    { type: 'inspectBranchMetadata', cwd, identity_only: true },
    { type: 'readBinaryFile', root: '/host/project', relative_path: target.path },
    { type: 'readBinaryFile', root: cwd, relative_path: target.path },
  ])
})

test('a historical file or unrelated checkout cannot silently show a live image', async () => {
  const { client, requests } = fixture(null)
  for (const source of ['base', 'head', 'worktree'] as const) {
    await expect(
      readFileImage(client, '/project', {
        path: 'a.png',
        source,
        root: source === 'worktree' ? '/other' : undefined,
      }),
    ).rejects.toThrow()
  }
  expect(requests).toHaveLength(0)
  for (const result of [
    { type: 'file', data: '' },
    { type: 'textFile', content: 'abc' },
  ])
    await expect(
      readFileImage(fixture(result).client, '/project', { path: 'a.png', source: 'worktree' }),
    ).rejects.toThrow()
})

const viewport = { width: 400, height: 300 }
const image = { width: 800, height: 600 }

test('the first view fits and centers both axes without enlarging small images', () => {
  const small = { width: 50, height: 80 }
  expect(imageBounds(small, viewport, fitImage(small, viewport))).toEqual({
    left: 175,
    top: 110,
    width: 50,
    height: 80,
  })
  expect(fitImage(image, viewport)).toEqual({ zoom: 0.5, pan: 0 })
  expect(fitImage({ width: 400, height: 1200 }, viewport).zoom).toBe(0.25)
})

test('zoom keeps the vertical cursor point fixed, pans clamp, and short images recenter', () => {
  const start = fitImage(image, viewport)
  expect(scrollImage(image, viewport, start, -20, 75, false)).toBe(start)
  const zoom = scrollImage(image, viewport, start, 100, 75, true)
  expect(imageBounds(image, viewport, zoom)).toEqual({
    width: 800,
    height: 600,
    left: -200,
    top: -75,
  })
  expect(scrollImage(image, viewport, zoom, -999, 0, false).pan).toBe(-300)
  expect(scrollImage(image, viewport, zoom, 999, 0, false).pan).toBe(0)
  expect(scrollImage(image, viewport, zoom, -100, 75, true)).toEqual(start)
  expect(scrollImage(image, viewport, start, 1e6, 0, true).zoom).toBe(32)
  const tiny = scrollImage(image, viewport, start, -1e6, 0, true)
  expect(tiny.zoom).toBe(0.05)
  expect(imageBounds(image, viewport, tiny).top).toBe(135)
})

test('only the live image request may publish after reconnect or navigation', async () => {
  const replies = Array.from({ length: 3 }, () => Promise.withResolvers<unknown>())
  let next = 0
  let status: ((state: string) => void) | undefined
  const client = {
    request: () => replies[next++]!.promise,
    subscribeConnectionState(listener: (state: string) => void) {
      status = listener
      listener('connected')
      return () => {
        status = undefined
      }
    },
  } as unknown as WakuClient
  const received: unknown[] = []
  const stop = watchFileImage(
    client,
    '/repo',
    { root: '/repo', path: 'a.png', source: 'worktree' },
    (file) => received.push(file),
  )
  status!('disconnected')
  status!('connected')
  replies[1]!.resolve({ type: 'workspace', result: { type: 'file', data: 'AP+A' } })
  replies[0]!.reject(new Error('expired'))
  await Bun.sleep(0)
  expect(received).toEqual([{ root: '/repo', source: 'data:image/png;base64,AP+A' }])
  status!('disconnected')
  status!('connected')
  stop()
  replies[2]!.resolve({ type: 'workspace', result: { type: 'file', data: 'AQ==' } })
  await Bun.sleep(0)
  expect(received).toHaveLength(1)
  expect(status).toBeUndefined()
})
