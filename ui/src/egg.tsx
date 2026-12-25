// Nothing to see here.
import { useState } from 'preact/hooks'
import gif from './egg/fireman.gif'
import still from './egg/fireman-still.png'
import { Dialog } from './ui'

/** Five taps in three seconds on what's inside. It takes no focus and looks like nothing. */
export function Egg({ children }: { children: preact.ComponentChildren }) {
  const [taps, setTaps] = useState<number[]>([])
  const [open, setOpen] = useState(false)
  // Somebody who asked for less motion gets the still picture, and can start it.
  const [moving, setMoving] = useState(true)
  const tap = () => {
    const now = Date.now()
    const recent = [...taps.filter((t) => now - t < 3000), now]
    setTaps(recent.length < 5 ? recent : [])
    if (recent.length === 5) { setMoving(!matchMedia('(prefers-reduced-motion: reduce)').matches); setOpen(true) }
  }
  return (
    <>
      <span onClick={tap} style={{ userSelect: 'none', touchAction: 'manipulation' }}>{children}</span>
      {open && <Dialog title="🚒" close={() => setOpen(false)}>
        <img src={moving ? gif : still} alt="A dancing fireman" style={{ width: '100%', maxWidth: '440px', justifySelf: 'center' }} />
        <div class="r end">
          {!moving && <button type="button" class="b" onClick={() => setMoving(true)}>Play</button>}
          <button type="button" class="b p" onClick={() => setOpen(false)}>Close</button>
        </div>
      </Dialog>}
    </>
  )
}
