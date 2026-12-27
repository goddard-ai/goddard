import { css } from '../styled-system/css/index.mjs'

export default {
  panel: css({
    display: 'flex',
    flexDirection: 'column',
    minHeight: 0,
    minWidth: 0,
    borderLeft: '1px solid var(--hairline)',
    color: 'var(--text)',
    background: 'var(--raised)',
  }),
  status: css({
    flex: 1,
    display: 'flex',
    flexDirection: 'column',
    alignItems: 'center',
    justifyContent: 'center',
    padding: '16px',
    gap: '6px',
    fontSize: 'calc(13px * var(--ui-font-scale, 1))',
    color: 'var(--text-tertiary)',
  }),
  body: css({
    flex: 1,
    minHeight: 0,
    minWidth: 0,
    overflow: 'auto',
    padding: '14px 16px 24px',
    paddingBottom: 'calc(24px + 210px * var(--ui-font-scale, 1))',
    _focusVisible: { outline: '2px solid var(--accent)' },
  }),
}
