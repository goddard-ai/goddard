import { AVAudioPlayer } from 'one/macos/AVFAudio'

export function playSpeechClip(bytes: ArrayBuffer, volume: number, done: () => void) {
  try {
    const player = AVAudioPlayer.initData(bytes)
    player.volume = Math.min(2, Math.max(0, volume))
    if (!player.play()) return null
    let timer: ReturnType<typeof setTimeout> | undefined
    function check() {
      if (player.isPlaying) timer = setTimeout(check, 100)
      else done()
    }
    timer = setTimeout(check, 100)
    return {
      remaining() {
        return player.duration - player.currentTime
      },
      pause() {
        clearTimeout(timer)
        player.pause()
      },
      resume() {
        player.play()
        timer = setTimeout(check, 100)
      },
      stop() {
        clearTimeout(timer)
        player.stop()
      },
    }
  } catch {
    return null
  }
}
