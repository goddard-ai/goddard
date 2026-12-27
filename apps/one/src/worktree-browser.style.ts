import { css } from '../styled-system/css/index.mjs'
export default {
  line: css({
    display: 'flex',
    alignItems: 'center',
    width: '100%',
    gap: '8px',
    minWidth: 0,
    '& > svg': { flexShrink: 0 },
  }),
  name: css({
    overflow: 'hidden',
    whiteSpace: 'nowrap',
    textOverflow: 'ellipsis',
    flexShrink: 0,
    maxWidth: '65%',
  }),
}
