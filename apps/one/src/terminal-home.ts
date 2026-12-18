import type { WakuClient } from '@waku/client'

/** Resolve the home directory on the host that will run the shell. */
export async function terminalHome(client: WakuClient): Promise<string> {
  const response = await client.request({
    type: 'workspace',
    operation: { type: 'browseDirectory', path: null },
  })
  if (
    response.type !== 'workspace' ||
    response.result.type !== 'directory' ||
    typeof response.result.home !== 'string' ||
    !response.result.home.trim()
  )
    throw new Error('Could not determine the daemon home directory.')
  return response.result.home
}
