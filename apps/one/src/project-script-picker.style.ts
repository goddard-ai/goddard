import { css } from '../styled-system/css/index.mjs'
export default {
  line: css({
    display: 'flex',
    alignItems: 'center',
    width: '100%',
    minWidth: 0,
    gap: '8px',
    '& > svg': { width: '14px', height: '14px', flexShrink: 0 },
  }),
  label: css({
    whiteSpace: 'nowrap',
    textOverflow: 'ellipsis',
    overflow: 'hidden',
    flexShrink: 0,
    maxWidth: '65%',
  }),
}
