import { css } from '../styled-system/css/index.mjs'

export default {
  row: css({
    display: 'flex',
    position: 'relative',
    flexDirection: 'column',
    alignItems: 'stretch',
    gap: '4px',
    minHeight: '51px',
  }),
  title: css({
    display: 'flex',
    alignItems: 'center',
    gap: '6px',
    minWidth: 0,
    lineHeight: '18px',
    fontSize: 'calc(13.5px * var(--ui-font-scale, 1))',
    color: 'var(--text)',
  }),
  detail: css({
    display: 'flex',
    alignItems: 'center',
    gap: '5px',
    minWidth: 0,
    minHeight: '15px',
    lineHeight: '15px',
    color: 'var(--text-tertiary)',
    fontSize: 'calc(12.5px * var(--ui-font-scale, 1))',
  }),
  detailText: css({ overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }),
  detailIcon: css({ flexShrink: 0 }),
  providerIcon: css({
    width: '12.5px',
    height: '12.5px',
    flexShrink: 0,
  }),
  spacer: css({ flex: 1 }),
}
