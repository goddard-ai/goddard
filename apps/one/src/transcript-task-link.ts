const prefix = 'goddard://task/'
const uuid = /^(?:[a-f\d]{32}|[a-f\d]{8}(?:-[a-f\d]{4}){3}-[a-f\d]{12})$/i

function taskLinkId(value: string | undefined): string | undefined {
  if (!value) return
  const id = value.length === 38 && value.startsWith('{') && value.endsWith('}')
    ? value.slice(1, -1)
    : value.length === 45 && value.startsWith('urn:uuid:')
      ? value.slice(9)
      : value
  if ((id.length !== 32 && id.length !== 36) || !uuid.test(id)) return
  const digits = id.replaceAll('-', '').toLowerCase()
  return [
    digits.slice(0, 8),
    digits.slice(8, 12),
    digits.slice(12, 16),
    digits.slice(16, 20),
    digits.slice(20),
  ].join('-')
}

export function transcriptTaskLink(target: string) {
  if (!target.startsWith(prefix)) return null
  const queryStart = target.indexOf('?')
  const path = queryStart < 0 ? target.slice(prefix.length) : target.slice(prefix.length, queryStart)
  const message = queryStart < 0
    ? undefined
    : target.slice(queryStart + 1).split('&').find((pair) => pair.startsWith('message='))?.slice(8)
  return { taskId: taskLinkId(path.replace(/\/+$/, '')), messageId: taskLinkId(message) }
}
