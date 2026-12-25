import { css } from '../styled-system/css/index.mjs'

export default {
  frame: css({ position: 'relative', flexShrink: 0, display: 'flex', minHeight: 0 }),
  content: css({ minHeight: 0, minWidth: 0 }),
}
