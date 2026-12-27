import { expect, test } from 'bun:test'
import { isProjectlessPath } from './projectless'

test('legacy daemon homes, dated folders and new projectless paths stay out of ordinary projects', () => {
  const root = '/home/alec/.goddard/projects'
  for (const directory of ['.goddard', '.waku']) {
    for (const suffix of ['', '/projects', '/projects/abc', '/2025-12-21', '/2025-12-21/session'])
      expect(isProjectlessPath('/home/alec/' + directory + suffix, root)).toBe(true)
    for (const suffix of ['/projectsite', '/2025-12-21-test', '/2025-1-01', '/dev/2025-01-01'])
      expect(isProjectlessPath('/home/alec/' + directory + suffix, root)).toBe(false)
  }
  expect(isProjectlessPath('/home/other/.waku/projects/task', root)).toBe(false)
  expect(isProjectlessPath('C:/home/.waku/2025-01-01/task', 'C:/home/.goddard/projects/')).toBe(
    true,
  )
})
