import { expect, test } from 'bun:test'
import { projectDisplayNames } from './project-display-names'

test('Files uses a registered name independently of checkout and host identity', () => {
  const name = projectDisplayNames(
    [
      { projects: [{ id: 'a', name: 'API', path: '/repo/service' }] },
      { hostId: 'ssh', projects: [{ id: 'a', name: 'Dashboard', path: '/repo/service' }] },
    ],
    'en',
  )
  expect(name('a')).toBe('API')
  expect(name('a', 'ssh')).toBe('Dashboard')
  expect(name('a', 'unknown')).toBeUndefined()
})

test('matching project names grow by the same number of ancestors across daemons', () => {
  const projects = [
    { id: 'a', name: 'dev', path: '/work/one/app/checkout' },
    { id: 'b', name: 'dev', path: '/work/two/app/checkout' },
    { id: 'c', name: 'dev', path: '/work/three/web/dev' },
  ]
  const name = projectDisplayNames(
    [{ projects }, { hostId: 'ssh', projects: [projects[0]!] }],
    'en',
  )
  expect(name('a')).toBe('one/app/dev')
  expect(name('a', 'ssh')).toBe('one/app/dev')
  expect(name('b')).toBe('two/app/dev')
  expect(name('c')).toBe('three/web/dev')
  const afterRemoval = projectDisplayNames(
    [{ projects: [projects[0]!] }, { hostId: 'ssh', projects: [projects[0]!] }],
    'en',
  )
  expect(afterRemoval('a')).toBe('dev')
  expect(afterRemoval('a', 'ssh')).toBe('dev')
})

test('root-level projects, renamed folders and Windows ancestors retain the display name', () => {
  const name = projectDisplayNames(
    [
      {
        projects: [
          { id: 'a', name: 'Tools', path: '/toolbox' },
          { id: 'b', name: 'Tools', path: '/work/scripts' },
          { id: 'c', name: 'Tools', path: 'D:\\src\\bin' },
        ],
      },
    ],
    'en',
  )
  expect(name('a')).toBe('/Tools')
  expect(name('b')).toBe('work/Tools')
  expect(name('c')).toBe('src/Tools')
})

test('projectless labels follow the desktop language and the owning daemon root', () => {
  const projects = [{ id: 'p', name: 'Custom', path: '/tasks/temp' }]
  const catalogs = [{ projects }, { hostId: 'ssh', projects, projectlessRoot: '/tasks/' }]
  expect(projectDisplayNames(catalogs, 'ja')('p')).toBe('Custom')
  expect(projectDisplayNames(catalogs, 'ja')('p', 'ssh')).toBe('プロジェクトなし')
  expect(projectDisplayNames(catalogs, 'zh-CN')('p', 'ssh')).toBe('无项目')
  expect(projectDisplayNames(catalogs, 'en')('p', 'ssh')).toBe('No project')
})
