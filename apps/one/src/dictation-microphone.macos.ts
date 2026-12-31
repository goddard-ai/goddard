import { DispatchQueue } from 'one/macos/Dispatch'
import {
  AVCaptureDevice,
  AVCaptureDeviceInput,
  AVCaptureSession,
  AVCaptureAudioDataOutput,
} from 'one/macos/AVFoundation'
import {
  AVAudioRecorder,
  AVFormatIDKey,
  AVLinearPCMBitDepthKey,
  AVLinearPCMIsBigEndianKey,
  AVLinearPCMIsFloatKey,
  AVNumberOfChannelsKey,
  AVSampleRateKey,
} from 'one/macos/AVFAudio'
import { FileHandle, FileManager, NSTemporaryDirectory, NSURL } from 'one/macos/Foundation'
import type { DictationMicrophone } from './composer-dictation'
import { dictationSamples } from './dictation-wave'

export const dictationMicrophone: DictationMicrophone = {
  async authorize() {
    const status = AVCaptureDevice.authorizationStatus('audio')
    return status === 'notDetermined'
      ? AVCaptureDevice.requestAccess('audio')
      : status === 'authorized'
  },
  start(uid) {
    if (uid) return recordDevice(uid)
    const path = NSTemporaryDirectory() + '/goddard-' + crypto.randomUUID() + '.wav'
    const recorder = AVAudioRecorder.initUrlSettings(NSURL.fileURLWithPath(path), pcmSettings())
    let reader: FileHandle | null = null
    try {
      if (!recorder.record()) throw new Error('Could not start microphone capture.')
      reader = FileHandle.initForReadingAtPath(path)
      if (!reader) throw new Error('Could not open microphone recording.')
      // Both handles remain open. No named recording survives a crash or quit.
      FileManager.default.removeItemAtPath(path)
      const file = reader
      return {
        cancel() {
          try {
            recorder.stop()
          } finally {
            file.close()
          }
        },
        finish() {
          try {
            recorder.stop()
            const length = file.seekToEnd()
            file.seekToOffset(0)
            return dictationSamples(file.readData(length))
          } finally {
            file.close()
          }
        },
      }
    } catch (error) {
      recorder.stop()
      reader?.close()
      recorder.deleteRecording()
      throw error
    }
  },
}

function pcmSettings() {
  return {
    [AVFormatIDKey]: 0x6c70636d, // kAudioFormatLinearPCM
    [AVSampleRateKey]: 16000,
    [AVNumberOfChannelsKey]: 1,
    [AVLinearPCMBitDepthKey]: 16,
    [AVLinearPCMIsBigEndianKey]: false,
    [AVLinearPCMIsFloatKey]: false,
  }
}

// AVAudioRecorder follows the system route. An explicit input must never
// fall back to that route when its device disappears.
function recordDevice(uid: string) {
  const device = AVCaptureDevice.devicesFor('audio').find(
    (d) => d.uniqueID === uid && d.isConnected,
  )
  if (!device || device.isSuspended) throw new Error('Microphone unavailable')
  const session = AVCaptureSession.init()
  const input = AVCaptureDeviceInput.init(device)
  if (!session.canAddInput(input)) throw new Error('Cannot attach microphone')
  session.addInput(input)
  const output = AVCaptureAudioDataOutput.init()
  if (!session.canAddOutput(output)) throw new Error('Cannot attach recording output')
  session.addOutput(output)
  output.audioSettings = pcmSettings()

  const chunks: Int16Array[] = []
  let active = true
  const delegate = {
    captureOutputDidOutputFrom(
      _output: unknown,
      buffer: import('one/macos/CoreMedia').CMSampleBuffer,
    ) {
      if (!active) return
      const data = buffer.dataBuffer
      if (!data || data.isEmpty) return
      // Copy the bytes before AVFoundation recycles the sample buffer.
      data.withUnsafeMutableBytes(0, (bytes) => {
        if (active) chunks.push(new Int16Array(bytes.slice(0)))
      })
    },
  }
  output.setSampleBufferDelegate(delegate, DispatchQueue.init('ai.goddard.dictation'))
  function stop() {
    active = false
    output.setSampleBufferDelegate(null, null)
    session.stopRunning()
  }
  try {
    session.startRunning()
    if (!session.isRunning) throw new Error('Cannot start microphone')
  } catch (error) {
    stop()
    throw error
  }
  return {
    cancel() {
      stop()
      chunks.length = 0
    },
    finish() {
      stop()
      const samples = new Int16Array(chunks.reduce((total, chunk) => total + chunk.length, 0))
      let offset = 0
      for (const chunk of chunks) {
        samples.set(chunk, offset)
        offset += chunk.length
      }
      return samples
    },
  }
}
