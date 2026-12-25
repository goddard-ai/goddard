import { FileAttributeKey, FileManager, NSURL } from 'one/macos/Foundation'
import { writePrivateFile } from './private-file.macos'
import { promptTemplateName } from './prompt-template-name'
import { revealWorkspacePath } from './workspace-tree-actions.macos'

export function savePromptTemplate(directory: string, name: string, text: string): string {
  const slug = promptTemplateName(name)
  if (!slug) throw new Error('Enter a name for the prompt.')
  const body = text.trim()
  if (!body) throw new Error('There is no prompt to save.')
  const path = directory + '/' + slug + '.md'
  if (FileManager.default.fileExistsAtPath(path))
    throw new Error(`A prompt named /${slug} already exists.`)
  writePrivateFile(directory, path, new TextEncoder().encode(body).buffer as ArrayBuffer, 'create')
  return slug
}

export function promptTemplateDirectory(): string {
  const home = NSURL.initString(FileManager.default.homeDirectoryForCurrentUser)?.path
  if (!home) throw new Error('Could not determine your home directory.')
  return home + '/.config/goddard/commands'
}

export function revealPromptTemplates(): void {
  const directory = promptTemplateDirectory()
  FileManager.default.createDirectoryAtPathWithIntermediateDirectoriesAttributes(
    directory, true, new Map([[FileAttributeKey.posixPermissions, 0o700]]),
  )
  revealWorkspacePath(directory)
}
