import { css } from '../styled-system/css/index.mjs'

export default {
  resize: css({
    position: 'absolute',
    top: 0,
    left: '-5px',
    width: '10px',
    height: '100%',
    cursor: 'col-resize',
    touchAction: 'none',
    zIndex: 1,
    '&:hover > div, &:active > div': { background: 'var(--accent)' },
    _focusVisible: { outline: '2px solid var(--accent)' },
  }),
  rightEdge: css({ left: 'auto', right: '-5px' }),
  bar: css({
    position: 'absolute',
    top: 0,
    left: '5px',
    width: '2px',
    height: '100%',
    pointerEvents: 'none',
  }),
}
