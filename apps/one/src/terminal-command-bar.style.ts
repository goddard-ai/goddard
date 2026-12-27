import { css } from '../styled-system/css/index.mjs'

export default {
  surface: css({
    position: 'relative',
    display: 'flex',
    flexDirection: 'column',
    flex: 1,
    minHeight: 0,
  }),
  bar: css({
    position: 'absolute',
    top: '6px',
    left: '10px',
    right: '20px',
    zIndex: 2,
    display: 'flex',
    flexDirection: 'column',
    gap: '4px',
    padding: '7px 10px',
    borderRadius: '10px',
    border: '1px solid var(--hairline)',
    background: 'var(--composer)',
    boxShadow: '0 10px 15px -3px rgba(0,0,0,0.1), 0 4px 6px -4px rgba(0,0,0,0.1)',
  }),
  row: css({ display: 'flex', alignItems: 'flex-start', gap: '8px' }),
  icon: css({
    width: '12.5px',
    height: '12.5px',
    marginTop: '3px',
    color: 'var(--accent)',
  }),
  input: css({
    flex: 1,
    minWidth: 0,
    padding: 0,
    border: 0,
    background: 'transparent',
    color: 'var(--text)',
    fontSize: 'calc(13px * var(--ui-font-scale, 1))',
    lineHeight: 'calc(18px * var(--ui-font-scale, 1))',
    _focusVisible: { outline: '1px solid var(--accent)', outlineOffset: '2px' },
  }),
  footer: css({
    paddingLeft: '20px',
    fontSize: 'calc(11px * var(--ui-font-scale, 1))',
    color: 'var(--text-ghost)',
  }),
  error: css({
    paddingLeft: '20px',
    fontSize: 'calc(11px * var(--ui-font-scale, 1))',
    color: 'var(--error, #d34d4d)',
  }),
}
