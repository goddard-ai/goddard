import { spawnSync } from 'node:child_process'
import { previewSignatureRequirement } from './preview-executables'

export function distributionOptions(args: readonly string[]) {
  const flags = [...args]
  const index = flags.indexOf('--distribution-team')
  if (index === -1) return { flags, team: undefined }
  const team = flags[index + 1]
  flags.splice(index, 2)
  if (!team || !/^[A-Z0-9]{10}$/.test(team) || flags.includes('--distribution-team'))
    throw new Error('Specify one ten-character Apple Team ID after --distribution-team.')
  if (!flags.includes('--release')) throw new Error('Distribution verification requires --release.')
  return { flags, team }
}

// Check the actual signed code, including tools outside the app's MacOS directory.
// The display output supplies runtime and timestamp metadata, never signer trust.
export function checkDistributionSignature(file: string, team: string, program: string) {
  if (!/^[A-Z0-9]{10}$/.test(team)) throw new Error('Invalid Apple Team ID.')
  const identity = previewSignatureRequirement(program, true)
  const requirement =
    'anchor apple generic and certificate leaf[subject.CN] = "Developer ID Application:"*' +
    ' and certificate leaf[subject.OU] = "' +
    team +
    '"' +
    (identity ? ' and ' + identity : '')
  const verify = spawnSync('/usr/bin/codesign', ['--verify', '--strict', '-R=' + requirement, file])
  if (verify.status !== 0)
    throw new Error(
      'Expected a valid Developer ID Application signature from the requested team on ' + file,
    )
  const details = spawnSync('/usr/bin/codesign', ['--display', '--verbose=4', file], {
    encoding: 'utf8',
  })
  if (details.status !== 0) throw new Error('Could not inspect the signature on ' + file)
  checkDistributionMetadata(details.stderr, file)
}

export function checkDistributionMetadata(metadata: string, file: string) {
  if (!/^CodeDirectory .*flags=0x[0-9a-f]+\([^)]*\bruntime\b[^)]*\)/m.test(metadata))
    throw new Error('Missing hardened runtime on ' + file)
  if (!/^Timestamp=\S/m.test(metadata)) throw new Error('Missing signing timestamp on ' + file)
}
