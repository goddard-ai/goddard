import type { Project, WakuClient } from '@waku/client'
import { FileManager, NSURL } from 'one/macos/Foundation'
import { useEffect, useRef, useState } from 'react'
import { pickMacProjectFolder } from './attachment-picker.macos'
import { desktopText, type DesktopLocale } from './desktop-language'
import { ProjectPathInUse, relocateProject, scanProjectFolders } from './project-location'
import { macProjectFiles } from './project-location.macos'

export function useProjectLocations(
  client: WakuClient | null,
  locale: DesktopLocale,
  label: (project: Project) => string,
  refresh: () => void,
  notify: (message: string, locate?: Project) => void,
) {
  const callbacks = useRef({ refresh, notify, locale, label })
  callbacks.current = { refresh, notify, locale, label }
  const [missing, setMissing] = useState(new Map<string, string>())
  const generation = useRef(0)
  const choosing = useRef(false)
  const [revision, rescan] = useState(0)
  function observe(project: Project, absent: boolean) {
    setMissing((previous) => {
      if (absent ? previous.get(project.id) === project.path : !previous.has(project.id))
        return previous
      const next = new Map(previous)
      if (absent) next.set(project.id, project.path)
      else next.delete(project.id)
      return next
    })
  }
  function failure(cause: unknown) {
    const { notify, locale, refresh, label } = callbacks.current
    refresh()
    notify(
      cause instanceof ProjectPathInUse
        ? desktopText(locale, 'errors.project_path_in_use', { name: label(cause.project) })
        : 'Could not confirm the project folder. Check the project and its worktrees.',
    )
  }
  useEffect(() => {
    if (!client) {
      setMissing(new Map())
      return
    }
    const stop = client.subscribeConnectionState((state) => {
      const visit = ++generation.current
      if (state !== 'connected' || choosing.current) return
      const current = () => generation.current === visit && client.connected
      void scanProjectFolders(
        client,
        macProjectFiles,
        current,
        observe,
        (project) => {
          const { refresh, notify, locale, label } = callbacks.current
          refresh()
          notify(desktopText(locale, 'project.relocated', { name: label(project) }))
        },
        failure,
      ).catch((cause) => {
        if (current()) failure(cause)
      })
    })
    return () => {
      generation.current++
      stop()
    }
  }, [client, revision])

  async function locate(project: Project) {
    if (!client?.connected || choosing.current) return
    const visit = ++generation.current
    const current = () => generation.current === visit && client.connected
    choosing.current = true
    try {
      const folder = await pickMacProjectFolder(
        desktopText(locale, 'project.locate_prompt', { name: label(project) }),
      )
      if (!folder || !current()) return
      await relocateProject(client, project, folder.path, macProjectFiles, current)
      if (!current()) return
      observe(project, false)
      refresh()
      const home = NSURL.initString(FileManager.default.homeDirectoryForCurrentUser)?.path
      const path =
        home && folder.path.startsWith(home + '/')
          ? '~' + folder.path.slice(home.length)
          : folder.path
      notify(desktopText(locale, 'project.relocated_to', { path }))
    } catch (cause) {
      if (current()) failure(cause)
    } finally {
      choosing.current = false
      rescan((value) => value + 1)
    }
  }

  function requireFolder(project: Project) {
    if (!client || macProjectFiles.directory(project.path)) return
    observe(project, true)
    const message = desktopText(locale, 'errors.project_folder_missing', { name: label(project) })
    notify(message, project)
    throw new Error(message)
  }
  return { missing, locate, requireFolder }
}
