// The tour for halos_admin: a panel above the page that points at things. It blocks nothing, so the
// steps can be done while it is open.
import { useEffect, useRef, useState } from 'preact/hooks'
import { post } from './api'
import { TOUR, type Step } from './guide'
import { activeJobs, go, leaving, set, say, explain, theEngine, useGet, useRoute, useStore, state } from './store'
import { Btn, part } from './ui'

export const isMain = () => state.session?.user?.name === 'halos_admin'

// The step is kept for this tab, so that a reload doesn't lose the place.
const KEPT = 'tour-step'
const kept = () => { try { return sessionStorage.getItem(KEPT) } catch { return null } }
const keep = (id: string | null) => { try { id ? sessionStorage.setItem(KEPT, id) : sessionStorage.removeItem(KEPT) } catch { /* private window */ } }
leaving.add(() => { keep(null); set({ tour: null }) })

let focus = false // the next step takes the focus, because someone asked for it
function show(id: string) {
  focus = true
  keep(id)
  set({ tour: id })
}
export function startTour() {
  show(TOUR[0].id)
  go(TOUR[0].page)
}
async function end() {
  keep(null)
  set({ tour: null, session: { ...state.session!, tour: 'done' } })
  await post('/tour/done')
}
const skip = () => end().catch((e) => say(explain(e), true))

export function Tour() {
  const s = useStore()
  const due = s.session?.tour
  useEffect(() => {
    if (!isMain() || s.tour) return
    if (kept()) set({ tour: kept() })
    else if (due === 'due') show(TOUR[0].id)
  }, [due])
  if (!isMain()) return null
  if (s.tour) return <Card id={s.tour} />
  if (due !== 'offer') return null
  return (
    <section class="pn c tour" aria-labelledby="tour-offer">
      <div class="r">
        <div class="grow"><h2 id="tour-offer">New: a tour of halOS</h2><p class="mut sm">A few short steps through the pages. You can also start it later under Help.</p></div>
        <button type="button" class="b p" onClick={startTour}>Take the tour</button>
        <Btn run={end}>No thanks</Btn>
      </div>
    </section>
  )
}

function Card({ id }: { id: string }) {
  const route = '/' + useRoute().join('/')
  // A machine without encrypted settings has no recovery key.
  const recovery = useGet<{ made: boolean | null }>('/recovery-key')
  const steps = TOUR.filter((x) => x.id !== 'recovery' || recovery.data?.made !== null)
  const at = Math.max(0, steps.findIndex((x) => x.id === id))
  const step = steps[at]
  const heading = useRef<HTMLHeadingElement>(null)
  const found = useMark(step.target)
  useEffect(() => {
    if (!focus) return
    focus = false
    // After the page has moved the focus to its own heading.
    const t = setTimeout(() => heading.current?.focus({ preventScroll: true }), 60)
    return () => clearTimeout(t)
  }, [step.id])
  const move = (to: Step) => { show(to.id); go(to.page) }
  const there = route === step.page || (step.page === '/dashboard' && route === '/')
  const last = at === steps.length - 1
  return (
    <section class="pn c tour" aria-labelledby="tour-title">
      <div class="r nw"><span class="mut sm fill">Tour, step {at + 1} of {steps.length}</span>{!last && <button type="button" class="b link" onClick={skip}>Skip the tour</button>}</div>
      <h2 id="tour-title" ref={heading} tabIndex={-1}>{step.title}</h2>
      <p class="lead">{step.text}</p>
      <Now id={step.id} />
      <div class="r">
        {at > 0 && <button type="button" class="b" onClick={() => move(steps[at - 1])}>Back</button>}
        {last ? <button type="button" class="b p" onClick={skip}>Finish</button> : <button type="button" class="b p" onClick={() => move(steps[at + 1])}>Next</button>}
        {!there ? <button type="button" class="b extra" onClick={() => go(step.page)}>Go to this step</button>
          : found && <button type="button" class="b extra" onClick={() => { const el = found(); el?.scrollIntoView({ block: 'center' }); el?.setAttribute('tabindex', '-1'); el?.focus({ preventScroll: true }) }}>Show me</button>}
        {!last && <a class="extra" href={'#/help/' + step.help}>Read more</a>}
      </div>
    </section>
  )
}

/** Outlines what the step is about, also when the page draws it later. Returns how to get at it. */
function useMark(target: string) {
  const [there, setThere] = useState(false)
  // Some steps are in the Settings window, which lies over the page.
  const get = () => document.querySelector<HTMLElement>(`dialog.settings [data-tour="${target}"]`) ?? document.querySelector<HTMLElement>(`.main [data-tour="${target}"]`)
  useEffect(() => {
    const main = document.querySelector('.app')
    if (!main) return
    let marked: Element | null = null
    const mark = () => {
      const el = get()
      setThere(!!el)
      if (el === marked) return
      marked?.removeAttribute('data-toured')
      el?.setAttribute('data-toured', '')
      marked = el
    }
    mark()
    const watch = new MutationObserver(mark)
    watch.observe(main, { childList: true, subtree: true })
    return () => { watch.disconnect(); marked?.removeAttribute('data-toured') }
  }, [target])
  return there ? get : null
}

/** What has happened already, for the steps that wait for something. */
function Now({ id }: { id: string }) {
  const { overview } = useStore()
  const e = theEngine(overview)
  const job = activeJobs(overview).find((j) => j.kind === 'model')
  const done = part(job ?? { total: 0, done: 0 } as never)
  const running = e?.state === 'running' || e?.state === 'asleep'
  const text = id === 'model' ? (job ? `Downloading ${job.title}${done === null ? '' : ', ' + Math.floor(done * 100) + '%'}.` : e?.model ? `Done: ${e.model.name} is chosen.` : '')
    : id === 'start' ? (running ? `Done: ${e!.model?.name} is running.` : e?.state === 'starting' || e?.state === 'installing' ? 'It is starting now.' : job ? 'Your model is still downloading.' : '')
      : id === 'chat' && !running ? 'Chat opens once a model is running. You can go on and come back.' : ''
  return <p class="sm" role="status">{text && <b>{text}</b>}</p>
}
