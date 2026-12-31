// AVAudioRecorder may insert metadata and alignment chunks before the samples.
// Accept only the mono signed PCM format the daemon expects.
export function dictationSamples(bytes: ArrayBuffer) {
  const view = new DataView(bytes)
  if (bytes.byteLength < 12 || view.getUint32(0) !== 0x52494646 || view.getUint32(8) !== 0x57415645)
    return new Int16Array()
  let pcm = false
  for (let offset = 12; offset + 8 <= bytes.byteLength;) {
    const chunk = view.getUint32(offset)
    const size = view.getUint32(offset + 4, true)
    const start = offset + 8
    if (start + size > bytes.byteLength) break
    if (chunk === 0x666d7420) {
      // fmt
      pcm =
        size >= 16 &&
        view.getUint16(start, true) === 1 &&
        view.getUint16(start + 2, true) === 1 &&
        view.getUint32(start + 4, true) === 16000 &&
        view.getUint16(start + 14, true) === 16
    }
    if (chunk === 0x64617461 && pcm && size % 2 === 0) return new Int16Array(bytes, start, size / 2)
    offset = start + size + (size % 2)
  }
  return new Int16Array()
}
