import { css } from '../styled-system/css/index.mjs'

export default {
  planning: css({ fontSize: '11px', color: 'var(--text-tertiary)', flexShrink: 0 }),
  overlay: css({
    position: 'absolute',
    pointerEvents: 'none',
    top: 0,
    right: 0,
    bottom: 0,
    display: 'flex',
  }),
  fade: css({ width: '28px', background: 'linear-gradient(90deg, transparent, var(--sidebar))' }),
  end: css({
    display: 'flex',
    alignItems: 'center',
    paddingRight: '8px',
    borderTopRightRadius: '9px',
    borderBottomRightRadius: '9px',
    background: 'var(--sidebar)',
  }),
  tag: css({
    display: 'flex',
    alignItems: 'center',
    height: '18px',
    paddingInline: '5px',
    borderRadius: '4px',
    border: '1px solid var(--hairline)',
    background: 'var(--raised)',
    fontSize: '11px',
    fontWeight: 500,
    color: 'var(--text-secondary)',
  }),
}
