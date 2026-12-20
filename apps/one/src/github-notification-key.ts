/** Match the desktop's host-independent owner/repository and PR number key. */
export function pullRequestNotificationKey(url: string): string | null {
  const match = /^[^:]+:\/\/[^/]+\/([^/]+)\/([^/]+)\/pull\/(\d+)(?:[/?#]|$)/.exec(url)
  if (!match) return null
  const number = Number(match[3])
  if (!Number.isSafeInteger(number)) return null
  return `${match[1]!.toLowerCase()}/${match[2]!.toLowerCase()}#${number}`
}
