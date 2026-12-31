import { AVCaptureDevice } from 'one/macos/AVFoundation'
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
  start() {
    const path = NSTemporaryDirectory() + '/goddard-' + crypto.randomUUID() + '.wav'
    const recorder = AVAudioRecorder.initUrlSettings(NSURL.fileURLWithPath(path), {
      [AVFormatIDKey]: 0x6c70636d, // kAudioFormatLinearPCM
      [AVSampleRateKey]: 16000,
      [AVNumberOfChannelsKey]: 1,
      [AVLinearPCMBitDepthKey]: 16,
      [AVLinearPCMIsBigEndianKey]: false,
      [AVLinearPCMIsFloatKey]: false,
    })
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
