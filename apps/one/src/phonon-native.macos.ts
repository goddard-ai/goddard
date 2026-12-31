import {
  Bundle,
  FileAttributeType,
  FileHandle,
  FileManager,
  NSURL,
  Pipe,
  Process,
  ProcessInfo,
} from 'one/macos/Foundation'
import { daemonSettingsDirectory, isPackagedPreview } from './desktop-directory.macos'
import { createPhonon, phononRevision } from './phonon'

function directory() {
  const base = daemonSettingsDirectory()
  if (!base?.startsWith('/')) throw new Error('No local model directory.')
  return base + '/phonon/' + phononRevision
}

// Only asset URLs and model paths are arguments. Prompt and WAV data stay
// in anonymous pipes and child diagnostics never enter the app's logs.
function run(path: string, args: string[], signal: AbortSignal, text?: string) {
  return new Promise<ArrayBuffer>((resolve, reject) => {
    const child = Process.init()
    const input = text === undefined ? null : Pipe.init()
    const output = text === undefined ? null : Pipe.init()
    const reader = output?.fileHandleForReading
    let writer = input?.fileHandleForWriting
    child.launchPath = path
    child.arguments = args
    child.environment = { PATH: '/usr/bin:/bin', LC_ALL: 'C' }
    child.standardInput = input ?? FileHandle.nullDevice
    child.standardOutput = output ?? FileHandle.nullDevice
    child.standardError = FileHandle.nullDevice
    let status: number | undefined
    let eof = !reader
    let settled = false
    let length = 0
    const chunks: ArrayBuffer[] = []
    const timeout = setTimeout(cancel, 185000)
    function cleanup() {
      settled = true
      clearTimeout(timeout)
      signal.removeEventListener('abort', cancel)
      if (reader) reader.readabilityHandler = null
      for (const handle of [reader, writer]) {
        try {
          handle?.close()
        } catch {}
      }
    }
    function cancel() {
      if (settled) return
      try {
        if (child.isRunning) child.terminate()
      } catch {}
      cleanup()
      reject(new Error('Local speech interrupted.'))
    }
    function finish() {
      if (settled || !eof || status === undefined) return
      if (status !== 0 || signal.aborted) return cancel()
      cleanup()
      const bytes = new Uint8Array(length)
      let offset = 0
      for (const chunk of chunks) {
        bytes.set(new Uint8Array(chunk), offset)
        offset += chunk.byteLength
      }
      resolve(bytes.buffer)
    }
    if (reader)
      reader.readabilityHandler = (handle) => {
        if (settled) return
        try {
          const data = handle.availableData
          if (!data.byteLength) {
            eof = true
            reader.readabilityHandler = null
            finish()
            return
          }
          length += data.byteLength
          if (length > 32 * 1024 * 1024) return cancel()
          chunks.push(data)
        } catch {
          cancel()
        }
      }
    child.terminationHandler = (process) => {
      status = process.terminationStatus
      finish()
    }
    signal.addEventListener('abort', cancel, { once: true })
    try {
      if (signal.aborted) return cancel()
      child.run()
      if (writer && text !== undefined) {
        writer.write(new TextEncoder().encode(text).buffer as ArrayBuffer)
        writer.close()
        writer = undefined
      }
    } catch {
      cancel()
    }
  })
}

function valid(path: string, size: number) {
  const files = FileManager.default
  if (!files.fileExistsAtPath(path)) return false
  const attributes = files.attributesOfItem(path)
  return attributes.get('type') === FileAttributeType.typeRegular && attributes.get('size') === size
}

export const phonon = createPhonon({
  async ensure(file, url, size, signal) {
    const files = FileManager.default
    const path = directory() + '/' + file
    if (valid(path, size)) return
    const dir = path.slice(0, path.lastIndexOf('/'))
    files.createDirectoryAtPathWithIntermediateDirectoriesAttributes(dir, true)
    const temp = dir + '/.' + crypto.randomUUID() + '.part'
    try {
      await run(
        '/usr/bin/curl',
        [
          '--disable',
          '--silent',
          '--fail',
          '--location',
          '--proto',
          '=https',
          '--max-time',
          '180',
          '--max-filesize',
          String(size),
          '--output',
          temp,
          url,
        ],
        signal,
      )
      if (signal.aborted || !valid(temp, size)) throw new Error('Phonon download failed.')
      if (valid(path, size)) return
      if (files.fileExistsAtPath(path))
        files.replaceItemAtURL(NSURL.initFileURLWithPath(path), NSURL.initFileURLWithPath(temp))
      else files.moveItemAtPathToPath(temp, path)
    } finally {
      if (files.fileExistsAtPath(temp)) files.removeItemAtPath(temp)
    }
  },
  async synthesize(voice, text, signal) {
    const executable = isPackagedPreview()
      ? Bundle.main.executablePath?.replace(/\/[^/]+$/, '/goddard-phonon')
      : ProcessInfo.processInfo.environment.GODDARD_ONE_PHONON
    if (!executable?.startsWith('/')) throw new Error('Missing Phonon executable.')
    const root = directory()
    return run(executable, [root, root + '/' + voice], signal, text)
  },
})
