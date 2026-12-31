import { phononVoices } from './voice-briefing-settings'

// Shared with the GPUI desktop. Each revision has its own cache directory.
export const phononRevision = '0a1604157a6c659480e779361a61f809451d0d49'
const modelUrl = 'https://huggingface.co/gradium/phonon-31m-en/resolve/' + phononRevision
const voicesUrl =
  'https://huggingface.co/gradium/phonon-voices/resolve/a0637bef1714e5a42545a52932fedd71ed9ed522/voices'
const voiceBytes = 256136

export type Phonon = (voice: string, text: string, signal: AbortSignal) => Promise<ArrayBuffer>
type Native = {
  ensure(file: string, url: string, bytes: number, signal: AbortSignal): Promise<void>
  synthesize(file: string, text: string, signal: AbortSignal): Promise<ArrayBuffer>
}

export function phononAssets(id: string) {
  const model: [string, number][] = [
    ['config.json', 4634],
    ['model.q8.gguf', 64512352],
    ['tokenizer.json', 277967],
    ['default-voice.safetensors', voiceBytes],
  ]
  const assets = model.map(([file, bytes]) => ({
    file,
    bytes,
    url: modelUrl + '/' + file,
  }))
  let voice = 'default-voice.safetensors'
  if (id !== 'default' && Object.hasOwn(phononVoices, id)) {
    voice = 'voices/' + id + '.safetensors'
    assets.push({ file: voice, bytes: voiceBytes, url: voicesUrl + '/' + id + '.safetensors' })
  }
  return { assets, voice }
}

function check(signal: AbortSignal) {
  if (signal.aborted) throw new Error('Local speech cancelled.')
}

export function createPhonon(native: Native): Phonon {
  // Limit CPU and memory to one model at a time, including eager jobs.
  let tail = Promise.resolve()
  return (id, text, signal) => {
    const job = tail.then(async () => {
      check(signal)
      if (!text.trim() || new TextEncoder().encode(text).length > 65536)
        throw new Error('Invalid local speech input.')
      const { assets, voice } = phononAssets(id)
      for (const asset of assets) {
        await native.ensure(asset.file, asset.url, asset.bytes, signal)
        check(signal)
      }
      const wav = await native.synthesize(voice, text, signal)
      check(signal)
      const header = new DataView(wav)
      if (
        wav.byteLength <= 44 ||
        header.getUint32(0) !== 0x52494646 ||
        header.getUint32(8) !== 0x57415645
      )
        throw new Error('Invalid local speech output.')
      return wav
    })
    tail = job.then(
      () => {},
      () => {},
    )
    return job
  }
}
