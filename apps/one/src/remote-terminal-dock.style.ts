import { css } from '../styled-system/css/index.mjs'

export default {
  expanded: css({
    position: 'absolute',
    inset: 0,
    zIndex: 1,
    display: 'flex',
    flexDirection: 'column',
    background: 'var(--raised)',
  }),
}
