// A 3D model that can be turned around.
import { useEffect, useRef, useState } from 'preact/hooks'

export function Turn3d({ url, name }: { url: string; name: string }) {
  const box = useRef<HTMLDivElement>(null)
  const [state, setState] = useState<'loading' | 'shown' | 'failed'>('loading')
  useEffect(() => {
    let gone = false
    let away: (() => void) | undefined
    setState('loading')
    Promise.all([import('./viewer3d'), fetch(url).then((r) => { if (!r.ok) throw new Error(); return r.arrayBuffer() })])
      .then(async ([{ show }, data]) => {
        if (gone || !box.current) return
        const end = await show(box.current, data)
        if (gone) return end()
        away = end
        setState('shown')
      })
      .catch(() => { if (!gone) setState('failed') })
    return () => { gone = true; away?.() }
  }, [url])
  return (
    <div class="c">
      <div ref={box} class="turn3d" role="img" aria-label={'3D model: ' + name} />
      <p class={state === 'failed' ? 'err' : 'mut sm'} role={state === 'failed' ? 'alert' : undefined}>
        {state === 'loading' ? 'Loading the 3D model' : state === 'failed' ? 'This browser can’t show the 3D model. Save the file and open it in another program.' : 'Drag to turn it. Pinch or scroll to zoom.'}
      </p>
    </div>
  )
}
