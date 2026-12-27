// Compile only the immutable tables already vendored by the desktop.
// See src/app/boss_moods/{agent,avvvatars}-LICENSE for the upstream notices.
export async function avatarTables() {
  const read = (file: string) =>
    Bun.file(new URL('../../../src/app/boss_moods/' + file, import.meta.url)).text()
  const colors = async (file: string) =>
    Array.from((await read(file)).matchAll(/"(#[a-f\d]{6})"/gi), (m) => m[1]!)
  const agent = await colors('agent.rs')
  const avv = await colors('avvvatars.rs')
  const rows = Array.from(
    (await read('agent_rows.rs')).matchAll(/\[\s*\d+,\s*\d+,\s*\d+,\s*\d+\s*\]/g),
    (m) => JSON.parse(m[0]) as number[],
  )
  const shapes = Array.from(
    (await read('avvvatars_shapes.rs')).matchAll(/r(#+)"(.*?)"\1/gs),
    (m) => m[2]!,
  )
  if (rows.length !== 1374 || agent.length !== 32 || avv.length !== 40 || shapes.length !== 60)
    throw new Error('Unexpected desktop avatar catalog format')
  return {
    rows,
    agent,
    background: avv.slice(0, 20),
    foreground: avv.slice(20),
    shapes,
    licenses: [await read('agent-LICENSE'), await read('avvvatars-LICENSE')],
  }
}
if (import.meta.main)
  await Bun.write(
    new URL('../src/avatar-tables.json', import.meta.url),
    JSON.stringify(await avatarTables()) + '\n',
  )
