import { providerMarks } from './provider-marks'

const marks: Record<
  string,
  {
    viewBox: string
    paths: readonly {
      d: string
      fillRule?: 'nonzero' | 'evenodd'
      clipRule?: 'nonzero' | 'evenodd'
      fillOpacity?: string
    }[]
  }
> = providerMarks

export function ProviderMark({
  name,
  className,
  size,
}: {
  name: keyof typeof providerMarks
  className?: string
  size?: number
}) {
  const mark = marks[name]!
  return (
    <svg
      className={className}
      width={size}
      height={size}
      viewBox={mark.viewBox}
      fill="currentColor"
      aria-hidden="true"
    >
      {mark.paths.map((path, index) => (
        <path key={index} {...path} />
      ))}
    </svg>
  )
}
