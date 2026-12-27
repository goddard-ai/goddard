import { zapMark } from './provider-marks'
export function Zap() {
  return (
    <svg aria-hidden="true" width="16" height="16" viewBox={zapMark.viewBox} fill="currentColor">
      {zapMark.paths.map((path, i) => (
        <path key={i} {...path} />
      ))}
    </svg>
  )
}
