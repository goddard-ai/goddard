import { existsSync } from 'node:fs'
import { link, mkdtemp, rm } from 'node:fs/promises'
import { dirname, join } from 'node:path'

export async function publishPreview(
  output: string,
  buildAndVerify: (archive: string) => Promise<void>,
) {
  if (existsSync(output)) throw new Error('Choose a new preview archive path.')
  const staging = await mkdtemp(join(dirname(output), '.goddard-preview-'))
  const archive = join(staging, 'Goddard-One.zip')
  try {
    await buildAndVerify(archive)
    // Same filesystem, atomic publication. Never replace a file that
    // arrived while the daemon and SSH checks were running.
    await link(archive, output)
  } finally {
    await rm(staging, { recursive: true, force: true })
  }
}
