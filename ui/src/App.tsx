import { useEffect, useState } from 'react'

type Status = 'checking' | 'ok' | 'error'

export default function App() {
  const [status, setStatus] = useState<Status>('checking')

  useEffect(() => {
    fetch('/api/health')
      .then((res) => setStatus(res.ok ? 'ok' : 'error'))
      .catch(() => setStatus('error'))
  }, [])

  return (
    <div className="flex min-h-screen items-center justify-center bg-slate-950 text-slate-100">
      <div className="text-center">
        <h1 className="text-3xl font-bold">nullnet-lab</h1>
        <p className="mt-2 text-slate-400">
          backend: <span className="font-mono">{status}</span>
        </p>
      </div>
    </div>
  )
}
