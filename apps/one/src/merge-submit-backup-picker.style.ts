import { css } from '../styled-system/css/index.mjs'

export default {
  detail: css({
    whiteSpace: 'pre-wrap',
    overflowWrap: 'anywhere',
    fontSize: 'calc(12.5px * var(--ui-font-scale, 1))',
    lineHeight: 'calc(17px * var(--ui-font-scale, 1))',
    color: 'var(--text-secondary)',
  }),
}
