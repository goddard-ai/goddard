import { desktopDirectory, isPackagedPreview } from './desktop-directory.macos'
import { Bundle, FileHandle, FileManager, Pipe, Process, ProcessInfo } from 'one/macos/Foundation'
import { managedDaemonEnvironment } from './managed-daemon-environment'
import { ManagedDaemonHostError, type ManagedDaemonHost } from './managed-daemon'

type Settings = Awaited<ReturnType<ManagedDaemonHost['loadSettings']>>

/** macOS process adapter. Settings are supplied by the desktop credential source. */
export function createMacDaemonHost(loadSettings: () => Promise<Settings>): ManagedDaemonHost {
  return {
    loadSettings,
    async spawn({ token, allowedOrigins, onStdout, onExit }) {
      const app = Bundle.main.executablePath
      if (!app || !app.includes('/'))
        throw new ManagedDaemonHostError('The application executable is unavailable.')
      const executable = `${app.slice(0, app.lastIndexOf('/'))}/goddard-daemon`
      if (!FileManager.default.isExecutableFile(executable))
        throw new ManagedDaemonHostError('The bundled daemon is missing or not executable.')
      const process = Process.init()
      const pipe = Pipe.init()
      const reader = pipe.fileHandleForReading
      const decoder = new TextDecoder()
      let closed = false
      let finished = false
      const cleanup = () => {
        if (closed) return
        closed = true
        reader.readabilityHandler = null
        try {
          reader.close()
        } catch {
          /* The process may have closed it already. */
        }
      }
      reader.readabilityHandler = (handle) => {
        try {
          const data = handle.availableData
          if (data.byteLength) onStdout(decoder.decode(data, { stream: true }))
          else cleanup()
        } catch {
          cleanup()
        }
      }
      process.terminationHandler = () => {
        finished = true
        cleanup()
        onExit()
      }
      process.launchPath = executable
      process.arguments = [
        '--bind',
        '127.0.0.1:0',
        '--parent-pid',
        String(ProcessInfo.processInfo.processIdentifier),
        ...allowedOrigins.flatMap((origin) => ['--allow-origin', origin]),
      ]
      process.environment = managedDaemonEnvironment(
        ProcessInfo.processInfo.environment,
        token,
        app,
        isPackagedPreview() ? desktopDirectory() : undefined,
      )
      process.standardInput = FileHandle.nullDevice
      process.standardOutput = pipe
      process.standardError = FileHandle.nullDevice
      try {
        process.run()
      } catch (cause) {
        cleanup()
        throw cause
      }
      const pid = process.processIdentifier
      return {
        pid,
        isAlive: () => !finished && process.isRunning,
        async terminate() {
          if (finished || !process.isRunning) {
            cleanup()
            return
          }
          process.terminate()
          const deadline = Date.now() + 1000
          while (process.isRunning && Date.now() < deadline)
            await new Promise<void>((resolve) => setTimeout(() => resolve(), 25))
          if (process.isRunning) throw new Error('The daemon did not stop.')
          cleanup()
        },
      }
    },
  }
}
