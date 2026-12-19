export type PaneTree = string | { first: PaneTree; second: PaneTree; down: boolean }
export const paneLimit = 9
export function paneIds(tree: PaneTree): string[] {
  return typeof tree === 'string' ? [tree] : [...paneIds(tree.first), ...paneIds(tree.second)]
}
export function paneGroup(groups: PaneTree[], id: string) {
  return groups.find((group) => paneIds(group).includes(id)) ?? id
}
export function splitPane(groups: PaneTree[], target: string, id: string, down: boolean) {
  const tree = paneGroup(groups, target)
  if (
    paneIds(tree).length >= paneLimit ||
    id === target ||
    groups.some((group) => paneIds(group).includes(id))
  )
    return groups
  function split(node: PaneTree): PaneTree {
    if (typeof node === 'string')
      return node === target ? { first: target, second: id, down } : node
    return { ...node, first: split(node.first), second: split(node.second) }
  }
  return [...groups.filter((group) => group !== tree), split(tree)]
}
export function removePane(groups: PaneTree[], id: string) {
  function remove(node: PaneTree): PaneTree | null {
    if (typeof node === 'string') return node === id ? null : node
    const first = remove(node.first)
    const second = remove(node.second)
    return first && second ? { ...node, first, second, down: node.down } : (first ?? second)
  }
  return groups.flatMap((group) => {
    const next = remove(group)
    return next && typeof next !== 'string' ? [next] : []
  })
}
export function paneFrames(tree: PaneTree) {
  const frames = new Map<string, { left: string; top: string; width: string; height: string }>()
  function visit(node: PaneTree, x: number, y: number, w: number, h: number) {
    if (typeof node === 'string') {
      frames.set(node, { left: x + '%', top: y + '%', width: w + '%', height: h + '%' })
      return
    }
    const width = node.down ? w : w / 2
    const height = node.down ? h / 2 : h
    visit(node.first, x, y, width, height)
    visit(node.second, x + w - width, y + h - height, width, height)
  }
  visit(tree, 0, 0, 100, 100)
  return frames
}
