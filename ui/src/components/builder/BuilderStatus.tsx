type Props = {
  kind: string
  onChangeRequested: () => void
}

/** The persisted-choice view: a status line plus the way back into
 * `BuilderPicker`. */
export function BuilderStatus({ kind, onChangeRequested }: Props) {
  return (
    <p className="text-slate-300">
      Builder: <span className="font-mono text-good">{kind}</span>{' '}
      <button
        onClick={onChangeRequested}
        className="text-accent underline hover:brightness-110"
      >
        change
      </button>
    </p>
  )
}
