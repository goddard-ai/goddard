const byteLimit = 128 * 1024
export const savedLines = 1200

// Rust stores plain text. Only line breaks may affect the terminal parser.
// In particular, never replay CSI, OSC, or C1 control characters from disk.
export function scrollbackOutput(bytes: Uint8Array) {
  const tail = bytes.subarray(Math.max(0, bytes.length - byteLimit))
  const snapshot = boundedText(new TextDecoder().decode(tail))
  return snapshot ? snapshot.replace(/\n/g, '\r\n') + '\r\n' : ''
}

export function boundedText(input: string) {
  const text = input.replace(/\t/g, ' ').replace(/[\u0000-\u0009\u000b-\u001f\u007f-\u009f]/g, '')
  const lines = text.split('\n').slice(-savedLines)
  // A byte cut through a UTF-8 character can expand to a replacement character.
  let snapshot = lines.join('\n')
  const encoded = new TextEncoder().encode(snapshot)
  if (encoded.length > byteLimit) {
    let start = encoded.length - byteLimit
    while ((encoded[start] & 192) === 128) start++
    const newline = encoded.indexOf(10, start)
    snapshot = new TextDecoder().decode(encoded.subarray(newline < 0 ? start : newline + 1))
  }
  return snapshot
}

export function legacyScrollbackPath(directory: string, id: string) {
  if (!/^[a-f0-9]{8}-(?:[a-f0-9]{4}-){3}[a-f0-9]{12}$/i.test(id)) return null
  return directory + '/terminal-scrollback/' + id.toLowerCase() + '.txt'
}
