import { expect, test } from 'bun:test'
import { previewDirectory } from './preview-directory'

test('preview rejects relative paths, user home and current and legacy installation roots', () => {
  const home = '/Users/test'
  const resolve = (path: string) => path.replace('/alias', home).replace(home + '/.waku', '/legacy')
  for (const path of [
    undefined,
    '/',
    'temp',
    '~/test',
    '/tmp/../Users/test',
    home,
    '/alias',
    '/alias/.Goddard/db',
    '/legacy',
    '/legacy/db',
    home + '/Library/Application Support/Goddard',
    home + '/Library/Application Support/Waku Debug/db',
  ])
    expect(previewDirectory(path, home, resolve)).toBeNull()
  expect(previewDirectory('/alias/.goddard-preview', home, resolve)).toBe(
    home + '/.goddard-preview',
  )
  expect(previewDirectory('/tmp/test', null, resolve)).toBeNull()
  expect(previewDirectory('/tmp/test', home, () => null)).toBeNull()
})
