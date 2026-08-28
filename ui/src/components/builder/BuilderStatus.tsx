type Props = {
  kind: string
  onChangeRequested: () => void
}

/** The persisted-choice view: a status line plus the way back into
 * `BuilderPicker`. */
export function BuilderStatus({ kind, onChangeRequested }: Props) {
  return (
    <p className="text-slate-300">
      Builder: <span className="font-mono text-emerald-400">{kind}</span>{' '}
      <button
        onClick={onChangeRequested}
        className="text-blue-400 underline hover:text-blue-300"
      >
        change
      </button>
    </p>
  )
}
