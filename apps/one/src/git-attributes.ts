import type { WakuClient } from '@waku/client'

// The same wildcard operation applies to '*' within a name and '**' between
// path components. Retry only the most recent wildcard, without recursion.
type Part = '*' | ((value: string) => boolean)
function matches(pattern: Part[], values: string[]) {
  let p = 0
  let v = 0
  let star = -1
  let retry = 0
  while (v < values.length) {
    const part = pattern[p]
    if (part === '*') {
      star = p++
      retry = v
    } else if (part?.(values[v]!)) {
      p++
      v++
    } else if (star >= 0) {
      p = star + 1
      v = ++retry
    } else return false
  }
  while (pattern[p] === '*') p++
  return p === pattern.length
}

function component(pattern: string): Part {
  if (pattern === '**') return '*'
  const chars = Array.from(pattern)
  const parts: Part[] = []
  for (let i = 0; i < chars.length; i++) {
    let ch = chars[i]!
    if (ch === '*') {
      parts.push('*')
      continue
    }
    if (ch === '?') {
      parts.push(() => true)
      continue
    }
    if (ch === '[') {
      let j = i + 1
      const negate = chars[j] === '!' || chars[j] === '^'
      if (negate) j++
      const ranges: [number, number][] = []
      while (j < chars.length && (chars[j] !== ']' || !ranges.length)) {
        const low = chars[j++]!.codePointAt(0)!
        let high = low
        if (chars[j] === '-' && chars[j + 1] && chars[j + 1] !== ']') {
          high = chars[j + 1]!.codePointAt(0)!
          j += 2
        }
        ranges.push([low, high])
      }
      if (j < chars.length) {
        parts.push((value) => {
          const point = value.codePointAt(0)!
          return ranges.some(([low, high]) => low <= point && point <= high) !== negate
        })
        i = j
        continue
      }
    }
    if (ch === '\\') {
      if (++i === chars.length) break
      ch = chars[i]!
    }
    parts.push((value) => value === ch)
  }
  return (value) => matches(parts, Array.from(value))
}

type Rule = { anchored: boolean; pattern: Part[]; language?: string }

function rules(content: string) {
  const result: Rule[] = []
  for (const raw of content.split('\n')) {
    const line = raw.trim()
    if (!line || line.startsWith('#') || !/linguist-language/i.test(line)) continue
    const fields = line.match(/(?:\\.|[^\s\\])+/gu)
    if (!fields) continue
    const [pattern, ...attrs] = fields.map((field) => field.replace(/\\(.)/gu, '$1'))
    if (!pattern || pattern.endsWith('/')) continue
    for (const attr of attrs.reverse()) {
      const match = /^(?:-?linguist-language|linguist-language=(.*))$/i.exec(attr)
      if (!match) continue
      const name = match[1]?.toLowerCase()
      const language = name === 'objective-c' ? 'objc' : name === 'objective-c++' ? 'cpp' : name
      result.push({
        anchored: pattern.includes('/'),
        pattern: pattern.replace(/^\//, '').split('/').map(component),
        language,
      })
      break
    }
  }
  return result
}

function parents(path: string) {
  const parts = path.split('/')
  if (
    parts.some((part) => !part || part === '.' || part === '..' || /[\\\0]/.test(part)) ||
    /^[a-z]:/i.test(path)
  )
    return []
  const dirs = ['']
  for (let i = 0; i < parts.length - 1; i++) dirs.push(dirs[i]! + parts[i] + '/')
  return dirs
}

/** Scope each read to this patch's checkout. A missing layer leaves the
 * parent declaration intact. A matching bare or unset attribute clears it. */
export async function reviewLanguages(
  client: WakuClient,
  root: string,
  paths: readonly string[],
  active: () => boolean,
) {
  const unique = new Set<string>()
  for (const path of paths) {
    if (!active()) break
    for (const dir of parents(path)) unique.add(dir)
  }
  const dirs = [...unique]
  // A slow remote should cost at most one timeout for the entire patch,
  // even when many directories have optional language declarations.
  const deadline = Date.now() + 5000
  const layers = new Map<string, Rule[]>()
  let next = 0
  async function load() {
    while (active() && next < dirs.length) {
      const timeoutMs = deadline - Date.now()
      if (timeoutMs <= 0) return
      const dir = dirs[next++]!
      try {
        const reply = await client.request(
          {
            type: 'workspace',
            operation: { type: 'readTextFile', root, relative_path: dir + '.gitattributes' },
          },
          undefined,
          undefined,
          { timeoutMs },
        )
        if (active() && reply.type === 'workspace' && reply.result.type === 'textFile')
          layers.set(dir, rules(reply.result.content))
      } catch {
        // Syntax metadata is optional, including on older remote daemons.
      }
    }
  }
  await Promise.all(Array.from({ length: Math.min(4, dirs.length) }, load))
  const declarations = new Map<string, string>()
  if (!active() || !layers.size) return declarations
  for (const [index, path] of paths.entries()) {
    if (index && index % 128 === 0) {
      await new Promise<void>((resolve) => setTimeout(resolve, 0))
      if (!active()) return new Map<string, string>()
    }
    for (const dir of parents(path)) {
      const layer = layers.get(dir)
      if (!layer?.length) continue
      const suffix = path.slice(dir.length).split('/')
      const basename = suffix.slice(-1)
      for (const rule of layer) {
        if (!matches(rule.pattern, rule.anchored ? suffix : basename)) continue
        if (rule.language === undefined) declarations.delete(path)
        else declarations.set(path, rule.language)
      }
    }
  }
  return declarations
}
