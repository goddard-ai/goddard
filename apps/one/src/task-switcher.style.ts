import { css } from '../styled-system/css/index.mjs'

export default {
  list: css({
    display: 'flex',
    flexDirection: 'column',
    overflowY: 'auto',
    maxHeight: 'max(34px, calc(100vh - 130px - min(16vh, 192px)))',
    outline: 'none',
  }),
  project: css({
    flexShrink: 0,
    maxWidth: '150px',
    overflow: 'hidden',
    textOverflow: 'ellipsis',
    whiteSpace: 'nowrap',
    color: 'var(--text-tertiary)',
    fontSize: '12px',
  }),
  status: css({
    display: 'flex',
    flexShrink: 0,
    width: '12px',
    justifyContent: 'center',
    alignItems: 'center',
  }),
  idle: css({
    width: '4px',
    height: '4px',
    background: 'var(--text-tertiary)',
    borderRadius: '50%',
  }),
}
