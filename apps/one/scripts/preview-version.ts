import { derivedBuildNumber } from '../../../scripts/version'

export function previewVersion(version: string, override?: string) {
  const short = version.split(/[-+]/, 1)[0]!
  if (!/^\d+\.\d+\.\d+$/.test(short)) throw new Error('Invalid desktop package version.')
  if (override !== undefined && !/^\d+(?:\.\d+){0,2}$/.test(override))
    throw new Error('Invalid GODDARD_BUILD_NUMBER.')
  return {
    CFBundleShortVersionString: short,
    CFBundleVersion: override ?? derivedBuildNumber(short),
  }
}
