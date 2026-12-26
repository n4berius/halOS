// Models and a folder on another machine, side by side: copy them either way.
import { useState } from 'preact/hooks'
import { del, post, put, type Drive, type InstalledModel, type Job, type Models, type Share, type ShareForm, type ShareModel, type ShareModels } from '../api'
import { bytes, plain } from '../format'
import { activeJobs, ask, refresh, say, useGet, useStore } from '../store'
import { Btn, Chip, Dialog, Form, RemovedBanner, RemovedMark, Wait, part } from '../ui'
import { Links } from './huggingface'

type Place = { id: string; name: string; share?: Share; drive?: Drive }

export function FromShare({ data, reload: reloadModels }: { data: Models | null; reload: () => void }) {
  const { data: shares, error, reload } = useGet<Share[]>('/shares')
  // A drive that is plugged in shows up by itself.
  const { data: drives, reload: lookForDrives } = useGet<Drive[]>('/usb', '', 4000)
  const [form, setForm] = useState<Share | 'new' | null>(null)
  const [picked, pick] = useState<string | null>(null)
  if (!shares) return <Wait error={error} retry={reload} />
  const places: Place[] = [...shares.map((s) => ({ id: s.id, name: s.name, share: s })), ...(drives ?? []).map((d) => ({ id: d.id, name: d.name + ' (USB)', drive: d }))]
  const place = places.find((s) => s.id === picked) ?? places[0]
  const { share, drive } = place ?? {}
  const usable = share ?? (drive && !drive.problem && !drive.ejected ? drive : undefined)
  return (
    <>
      <p class="mut lead">Copy models between this machine and a NAS, another computer or a USB drive. Copying never deletes anything on either side.</p>
      {!place && <section class="pn c"><h2>Nothing connected yet</h2><p class="mut">Plug in a USB drive and it shows up here. Or connect a shared folder: you need its address, and usually the name and password you use to open it on your computer.</p><button type="button" class="b p" onClick={() => setForm('new')}>Connect a share</button></section>}
      {place && <section class="pn c">
        <div class="r">
          {places.length > 1
            ? <label class="r grow"><b>Copy with</b><select class="in" style={{ width: 'auto', maxWidth: '100%' }} value={place.id} onChange={(e) => pick(e.currentTarget.value)}>{places.map((s) => <option key={s.id} value={s.id}>{s.name}</option>)}</select></label>
            : <h2 class="grow" style={{ overflowWrap: 'anywhere' }}>{place.name}</h2>}
          <button type="button" class="b" onClick={() => setForm('new')}>{shares.length ? 'Connect another share' : 'Connect a share'}</button>
        </div>
        {share && <div class="r">
          <span class="mut sm grow">{share.kind === 'smb' ? `SMB, ${share.user ? 'signed in as ' + share.user : 'as a guest'}` : 'NFS'}. {share.write ? 'Models can be copied both ways.' : 'Read only: models can only be copied from it.'}</span>
          <button type="button" class="b s" aria-label={'Change ' + share.name} onClick={() => setForm(share)}>Change</button>
          <button type="button" class="b s d" aria-label={'Remove ' + share.name} onClick={() => ask({ title: 'Remove this share?', text: 'halOS forgets the address and the password. Models stay where they are, on both sides.', ok: 'Remove', danger: true, run: async () => { await del('/shares/' + share.id); pick(null); reload() } })}>Remove</button>
        </div>}
        {drive && <div class="r">
          <span class="mut sm grow">USB drive, {drive.format}, {bytes(drive.size)}. It is for copying: models don’t run from it.</span>
          {!drive.problem && (drive.ejected
            ? <Btn busy="Opening" run={async () => { await post(`/usb/${drive.id}/open`); lookForDrives() }}>Use it again</Btn>
            : <Btn busy="Removing" run={async () => { pick(drive.id); await post(`/usb/${drive.id}/eject`); lookForDrives() }}>Safely remove</Btn>)}
        </div>}
        {drive?.ejected && <p class="note" role="status"><span aria-hidden="true">✓</span> You can unplug {drive.name} now.</p>}
        {drive?.problem && <p class="note wa">{drive.problem}.</p>}
      </section>}
      {place && usable && (data ? <Sides key={place.id + share?.write} id={place.id} name={share?.name ?? drive!.name} noun={share ? 'share' : 'drive'} writable={share ? share.write : true} data={data} reloadModels={reloadModels} change={() => share && setForm(share)} /> : <Wait error="" retry={reloadModels} />)}
      {form && <Connect old={form === 'new' ? null : form} close={() => setForm(null)} done={(s) => { setForm(null); pick(s.id); reload(); say('Connected to ' + s.name) }} />}
    </>
  )
}

/** Shape and words tell it apart, not only the color. */
function Mark({ is, children }: { is: 'yes' | 'no' | 'busy'; children: string }) {
  return <span class={'presence ' + is}><span class="glyph" aria-hidden="true">{is === 'yes' ? '✓' : is === 'no' ? '✗' : '⚠'}</span><span>{children}</span></span>
}

const percent = (j: Job) => { const p = part(j); return j.state === 'paused' ? ', paused' : p === null || !j.done ? '' : ` ${Math.floor(p * 100)}%` }
const toggle = (all: string[], x: string) => all.includes(x) ? all.filter((y) => y !== x) : [...all, x]
const theirKey = (m: { path: string; name: string }) => m.path + '\n' + m.name

function Sides({ id, name, noun, writable, data, reloadModels, change }: { id: string; name: string; noun: 'share' | 'drive'; writable: boolean; data: Models; reloadModels: () => void; change: () => void }) {
  const { overview } = useStore()
  const jobs = activeJobs(overview).filter((j) => j.share === id)
  // Look again when a copy starts or ends.
  const watch = (overview?.jobs ?? []).filter((j) => j.share === id).map((j) => j.id + j.state).join()
  const { data: there, error, reload } = useGet<ShareModels>(`/shares/${id}/models`, watch)
  const [mine, setMine] = useState<string[]>([])
  const [theirs, setTheirs] = useState<string[]>([])
  const [confirm, setConfirm] = useState<'send' | 'fetch' | null>(null)
  const [checked, setChecked] = useState({ size: 0, free: null as number | null })

  const sending = (m: InstalledModel) => jobs.find((j) => j.sends === m.id)
  const fetching = (m: ShareModel) => jobs.find((j) => j.fetches && theirKey(j.fetches) === theirKey(m))
  const canSend = (m: InstalledModel) => !!there && !there.present.includes(m.id) && !sending(m) && !m.fixed && !m.updating
  const send = data.installed.filter((m) => mine.includes(m.id) && canSend(m))
  const fetch = (there?.models ?? []).filter((m) => theirs.includes(theirKey(m)) && !fetching(m))
  const groups: [string, InstalledModel[]][] = ([
    ['Chat models', data.installed.filter((m) => m.kind === 'main' && m.engine && !m.makes)],
    ['Music and sound effects', data.installed.filter((m) => m.kind === 'main' && m.engine && m.makes)],
    ['NPU helpers', data.installed.filter((m) => m.kind === 'npu')],
    ['No engine can run these', data.installed.filter((m) => m.kind === 'main' && !m.engine)],
  ] as [string, InstalledModel[]][]).filter(([, l]) => l.length)

  const askSend = async () => {
    setChecked(await post(`/shares/${id}/send/check`, { models: send.map((m) => m.id) }))
    setConfirm('send')
  }

  return (
    <>
      <div class="sides">
        <section class="pn c tight" aria-label="This machine">
          <div class="r"><h2>This machine</h2><span class="sp" /><span class="mut sm">{bytes(data.disk.room)} free</span></div>
          {!data.installed.length && <p class="mut">No models here yet.</p>}
          {groups.map(([title, list]) => <div key={title}>
            {groups.length > 1 && <h3 class="side-group">{title}</h3>}
            <ul class="ml">{list.map((m) => {
              const job = sending(m)
              const on = !!there?.present.includes(m.id)
              return (
                <li key={m.id} class="side-row">
                  <input type="checkbox" aria-label={'Pick ' + m.name + ' on this machine'} disabled={!canSend(m)} checked={mine.includes(m.id) && canSend(m)} onChange={() => setMine(toggle(mine, m.id))} />
                  <div>
                    <span class="named">{m.refusals_removed && <RemovedMark accepted={m.accepted} />}<b>{m.name}</b></span>
                    <div class="side-what">
                      {job ? <Mark is="busy">{`Copying to the ${noun}` + percent(job)}</Mark> : !there ? null : on ? <Mark is="yes">{`On the ${noun}`}</Mark> : <Mark is="no">{`Not on the ${noun}`}</Mark>}
                      <span class="mut">{bytes(m.size)}{m.fixed && !on && '. halOS builds this one here, so it can’t be copied'}</span>
                    </div>
                  </div>
                </li>
              )
            })}</ul>
          </div>)}
        </section>
        <div class={'arrows' + (send.length || fetch.length ? ' picked' : '')}>
          <Btn kind="p" busy="Checking" disabled={!writable || !send.length} label={`Copy the picked models to the ${noun}`} run={askSend}><span class="wide" aria-hidden="true">&gt;&gt;</span><span class="narrow">Copy to the {noun} ↓</span></Btn>
          <button type="button" class="b p" disabled={!fetch.length} aria-label="Copy the picked models to this machine" onClick={() => setConfirm('fetch')}><span class="wide" aria-hidden="true">&lt;&lt;</span><span class="narrow">Copy to this machine ↑</span></button>
          {!writable && <p class="mut sm">Read only. <button type="button" class="lk" onClick={change}>Change</button> to copy to it.</p>}
        </div>
        <section class="pn c tight" aria-label={`The ${noun}`}>
          <div class="r"><h2>The {noun}</h2><span class="sp" />{there?.free != null && <span class="mut sm">{bytes(there.free)} free</span>}<Btn busy="Looking" run={() => reload()}>Look again</Btn></div>
          {error ? <p class="err" role="alert"><Links text={error} /></p>
            : !there ? <p class="mut r" role="status"><span class="spin" />Looking through the {noun}</p> : <>
              <ul class="ml">{there.models.map((m) => {
                const job = fetching(m)
                const key = theirKey(m)
                return (
                  <li key={key} class="side-row">
                    <input type="checkbox" aria-label={`Pick ${m.label} on the ${noun}`} disabled={!!job} checked={theirs.includes(key) && !job} onChange={() => setTheirs(toggle(theirs, key))} />
                    <div>
                      <b style={{ overflowWrap: 'anywhere' }}>{m.label}</b> {m.npu && <Chip>NPU helper</Chip>}{m.format === 'loom' && <Chip>Loom</Chip>}{m.refusals_removed && <Chip kind="er">Refusals removed</Chip>}{m.cant_run && <> <Chip kind="wa">Can’t run yet</Chip></>}
                      <div class="side-what">
                        {job ? <Mark is="busy">{'Copying to this machine' + percent(job)}</Mark> : m.here ? <Mark is="yes">On this machine</Mark> : <Mark is="no">Not on this machine</Mark>}
                        <span class="mut">{bytes(m.size)} in {m.path || 'the top folder'}{m.missing > 0 && `. ${bytes(m.missing)} more comes from Hugging Face`}</span>
                      </div>
                      {m.cant_run && <p class="mut sm">{m.cant_run}</p>}
                    </div>
                  </li>
                )
              })}</ul>
              {!there.models.length && <p class="mut">No model here that an engine on this machine can run.</p>}
              {there.note && <p class="note"><Links text={there.note} /></p>}
              {there.more && <p class="note wa">This {noun} holds more than halOS looks through. Connect the folder that holds your models to see all of them.</p>}
            </>}
        </section>
      </div>
      {confirm === 'send' && <Confirm title={'Copy ' + plain(send.length, 'model') + ` to the ${noun}?`} close={() => setConfirm(null)} names={send.map((m) => m.name)} removed={[]}
        text={`${bytes(checked.size)} goes to ${name}, into the folder halos-models.${checked.free === null ? '' : ` ${bytes(checked.free)} is free there.`} halOS may write there. The models stay on this machine too.`}
        run={async () => { for (const m of send) await post(`/shares/${id}/send`, { model: m.id }); setMine([]); await refresh() }} />}
      {confirm === 'fetch' && <Fetch id={id} list={fetch} free={data.disk.room} close={() => setConfirm(null)} done={async () => { setTheirs([]); await refresh(); reloadModels() }} />}
    </>
  )
}

function Fetch({ id, list, free, close, done }: { id: string; list: ShareModel[]; free: number; close: () => void; done: () => Promise<void> }) {
  const size = list.reduce((a, m) => a + m.size + m.missing, 0)
  const again = list.filter((m) => m.here).length
  if (size > free) return (
    <Dialog title="Not enough room" close={close}>
      <p class="note wa">These need {bytes(size)} and {bytes(free)} is free on this machine. Pick fewer, or delete a model you don’t use.</p>
      <div class="r"><button type="button" class="b" onClick={close}>Close</button></div>
    </Dialog>
  )
  return <Confirm title={'Copy ' + plain(list.length, 'model') + ' to this machine?'} close={close} names={list.map((m) => m.label)} removed={[...new Set(list.filter((m) => m.refusals_removed).map((m) => m.repo))]}
    text={`${bytes(size)} to copy, ${bytes(free)} is free here. Nothing on the other side changes.${again ? ' Some look like they are here already.' : ''}`}
    run={async () => { for (const m of list) await post(`/shares/${id}/copy`, { path: m.path, name: m.name }); await done() }} />
}

function Confirm({ title, text, names, removed, run, close }: { title: string; text: string; names: string[]; removed: string[]; run: () => Promise<void>; close: () => void }) {
  const [yes, setYes] = useState(false)
  return (
    <Dialog title={title} close={close}>
      <ul class="files">{names.map((n, i) => <li key={i} style={{ overflowWrap: 'anywhere' }}>{n}</li>)}</ul>
      <p class="mut">{text}</p>
      {removed.length > 0 && <RemovedBanner />}
      <Form ok={removed.length ? 'Accept and copy' : 'Copy'} busy="Starting" disabled={removed.length > 0 && !yes} onCancel={close} run={async () => { for (const repo of removed) await post('/models/accept', { repo }); await run(); close() }}>
        {removed.length > 0 && <>
          <p>Its maker changed it so that it no longer turns requests down. It can write harmful, illegal, offensive or false things, and halOS doesn’t filter them. Everyone who can chat here or has an API key can use it while it runs.</p>
          <label class="radio"><input type="checkbox" checked={yes} onChange={(e) => setYes(e.currentTarget.checked)} /><span>I understand this and accept responsibility for how this model is used.</span></label>
        </>}
      </Form>
    </Dialog>
  )
}

export function Connect({ old, close, done }: { old: Share | null; close: () => void; done: (s: Share) => void }) {
  const [f, setF] = useState<ShareForm>(old ? { ...old, password: '' } : { kind: 'smb', server: '', folder: '', user: '', password: '', write: false })
  const set = (k: keyof ShareForm) => (e: { currentTarget: HTMLInputElement }) => setF({ ...f, [k]: e.currentTarget.value })
  const kind = (k: Share['kind'], name: string, text: string) => (
    <label class="radio"><input type="radio" name="kind" checked={f.kind === k} onChange={() => setF({ ...f, kind: k })} /><span class="fill"><b>{name}</b> <span class="mut">{text}</span></span></label>
  )
  const field = (label: string, input: preact.JSX.Element, hint?: string) => <label class="c" style={{ gap: '6px' }}><b>{label}</b>{input}{hint && <span class="mut sm">{hint}</span>}</label>
  return (
    <Dialog title={old ? 'Change the share' : 'Connect a share'} close={close}>
      <Form ok="Connect" busy="Connecting" run={async () => done(await put<Share>('/shares', f))} onCancel={close}>
        <div>{kind('smb', 'SMB', 'Windows, Mac and most NAS')}{kind('nfs', 'NFS', 'Linux and some NAS')}</div>
        {field('Server', <input class="in" required autocomplete="off" autocapitalize="none" spellcheck={false} placeholder="nas.local or 192.168.1.20" value={f.server} onInput={set('server')} />)}
        {field('Shared folder', <input class="in" autocomplete="off" autocapitalize="none" spellcheck={false} placeholder={f.kind === 'smb' ? 'models' : '/volume1/models'} value={f.folder} onInput={set('folder')} />, f.kind === 'nfs' ? 'The full path as the server lists it. The server must offer NFS 4 and allow this machine.' : undefined)}
        {f.kind === 'smb' && <>
          {field('Name', <input class="in" autocomplete="off" autocapitalize="none" spellcheck={false} value={f.user} onInput={set('user')} />, 'Leave it empty if the folder is open to everyone.')}
          {field('Password', <input class="in" type="password" autocomplete="new-password" value={f.password} onInput={set('password')} />, old?.user ? 'Leave it empty to keep the one you saved.' : undefined)}
        </>}
        <fieldset style={{ border: 0, padding: 0, margin: 0 }}><legend style={{ fontWeight: 600, padding: '0 0 6px' }}>What halOS may do there</legend>
          <label class="radio"><input type="radio" name="write" checked={!f.write} onChange={() => setF({ ...f, write: false })} /><span class="fill"><b>Read only</b> <span class="mut">Models can be copied from it</span></span></label>
          <label class="radio"><input type="radio" name="write" checked={!!f.write} onChange={() => setF({ ...f, write: true })} /><span class="fill"><b>Copy models both ways</b> <span class="mut">halOS adds them in a folder named halos-models</span></span></label>
        </fieldset>
      </Form>
    </Dialog>
  )
}
