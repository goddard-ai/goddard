import { expect, test } from 'bun:test'
import { previewVersion } from './preview-version'

test('One uses the desktop release version and build number for both daemon profiles', () => {
  for (const version of ['0.18.0', '0.18.0-rc.1', '0.18.0+preview']) {
    expect(previewVersion(version)).toEqual({
      CFBundleShortVersionString: '0.18.0',
      CFBundleVersion: '18000',
    })
  }
  expect(previewVersion('1.2.3', '1002003.7')).toEqual({
    CFBundleShortVersionString: '1.2.3',
    CFBundleVersion: '1002003.7',
  })
})

test('invalid bundle metadata fails before signing', () => {
  for (const value of ['', 'v1.0', '1.2.3.4', '42-beta'])
    expect(() => previewVersion('0.18.0', value)).toThrow('GODDARD_BUILD_NUMBER')
  expect(() => previewVersion('invalid', '42')).toThrow('package version')
})
