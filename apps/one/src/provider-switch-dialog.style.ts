import { css } from '../styled-system/css/index.mjs'
export default {
  warning: css({
    paddingTop: '4px',
    display: 'flex',
    gap: '7px',
    color: 'var(--warning)',
    '& svg': { marginTop: '2px', flexShrink: 0 },
    '& span': { minWidth: 0, flex: 1 },
  }),
}
