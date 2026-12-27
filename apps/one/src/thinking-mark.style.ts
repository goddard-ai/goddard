import { css } from '../styled-system/css/index.mjs'
const layer = { position: 'absolute', top: 0, left: 0, width: '28px', height: '21.875px' } as const
const reduced = { '@media (prefers-reduced-motion: reduce)': { animation: 'none' } } as const
export default {
  face: css(layer),
  sway: css({
    ...layer,
    position: 'relative',
    flexShrink: 0,
    transformOrigin: '19.775px 6.3px',
    animation: 'thinking-sway 6s ease-in-out infinite',
    ...reduced,
  }),
  rock: css({
    ...layer,
    transformOrigin: '21.7px 5.25px',
    animation: 'thinking-rock 2s ease-in-out infinite',
    ...reduced,
  }),
  head: css({
    ...layer,
    transformOrigin: '21.7px 5.25px',
    animation: 'thinking-head 34s linear infinite',
    ...reduced,
  }),
  ear: css({
    ...layer,
    transformOrigin: '21.35px 5.25px',
    animation: 'thinking-ear 18s linear infinite',
    ...reduced,
  }),
  earBack: css({
    ...layer,
    transformOrigin: '11.9px 2.8px',
    animation: 'thinking-ear-back 18s linear infinite',
    ...reduced,
  }),
  blink: css({
    ...layer,
    opacity: 0,
    animation: 'thinking-blink 20s ease-in-out infinite',
    ...reduced,
  }),
}
