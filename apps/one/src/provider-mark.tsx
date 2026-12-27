import { goddardMark, providerMarks } from './provider-marks'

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
> = { ...providerMarks, goddard: goddardMark }

export function GoddardMark({ className }: { className: string }) {
  return <Mark name="goddard" className={className} />
}

export function ProviderMark(props: {
  name: keyof typeof providerMarks
  className?: string
  size?: number
}) {
  return <Mark {...props} />
}

function Mark({
  name,
  className,
  size,
}: {
  name: keyof typeof providerMarks | 'goddard'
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
