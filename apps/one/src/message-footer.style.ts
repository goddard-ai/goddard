import { css } from '../styled-system/css/index.mjs'
export default {
  row: css({
    '&:hover [data-message-actions], &:focus-within [data-message-actions]': { opacity: 1 },
  }),
  actions: css({
    display: 'flex',
    alignItems: 'center',
    gap: '1px',
    height: '27px',
    opacity: 0,
    minWidth: 0,
    '&[data-author=user]': { justifyContent: 'flex-end' },
    '&[data-author=assistant]': { marginLeft: '-7px' },
  }),
  timestamp: css({
    height: '27px',
    paddingInline: '4px',
    display: 'flex',
    alignItems: 'center',
    fontSize: 'calc(12.5px * var(--ui-font-scale, 1))',
    lineHeight: 'calc(14px * var(--ui-font-scale, 1))',
    whiteSpace: 'nowrap',
    color: 'var(--text-ghost)',
  }),
}
