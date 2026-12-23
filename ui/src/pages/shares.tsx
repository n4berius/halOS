// Models from a folder on another machine: connect it, look around, copy.
import { useState } from 'preact/hooks'
import { del, post, put, type Share, type ShareFolder, type ShareForm, type ShareModel } from '../api'
import { bytes } from '../format'
import { ask, go, refresh, say, useGet } from '../store'
import { Btn, Chip, Dialog, Form, Wait } from '../ui'
import { Links } from './huggingface'

export function FromShare({ free }: { free: number }) {
  const { data, error, reload } = useGet<Share[]>('/shares')
  const [form, setForm] = useState<Share | 'new' | null>(null)
  const [open, setOpen] = useState<string | null>(null)
  if (!data) return <Wait error={error} retry={reload} />
  return (
    <>
      <p class="mut lead">Copy models you already have from a NAS or another computer. halOS only reads from it and changes nothing there.</p>
      {data.map((s) => (
        <section key={s.id} class="pn c">
          <div class="r">
            <div class="grow"><h2 style={{ overflowWrap: 'anywhere' }}>{s.name}</h2><p class="mut sm">{s.kind === 'smb' ? `SMB, ${s.user ? 'signed in as ' + s.user : 'as a guest'}` : 'NFS'}</p></div>
            <button type="button" class={open === s.id ? 'b' : 'b p'} aria-expanded={open === s.id} onClick={() => setOpen(open === s.id ? null : s.id)}>{open === s.id ? 'Close' : 'Look for models'}</button>
            <button type="button" class="b" aria-label={'Change ' + s.name} onClick={() => setForm(s)}>Change</button>
            <button type="button" class="b d" aria-label={'Remove ' + s.name} onClick={() => ask({ title: 'Remove this share?', text: 'halOS forgets the address and the password. Models you copied stay, and nothing changes on the other machine.', ok: 'Remove', danger: true, run: async () => { await del('/shares/' + s.id); reload() } })}>Remove</button>
          </div>
          {open === s.id && <Folder key={s.id} share={s} free={free} />}
        </section>
      ))}
      {!data.length && <section class="pn c"><h2>No share connected yet</h2><p class="mut">You need its address, and usually the name and password you use to open it on your computer.</p><button type="button" class="b p" onClick={() => setForm('new')}>Connect a share</button></section>}
      {data.length > 0 && <div><button type="button" class="b" onClick={() => setForm('new')}>Connect another share</button></div>}
      {form && <Connect old={form === 'new' ? null : form} close={() => setForm(null)} done={(s) => { setForm(null); setOpen(s.id); reload(); say('Connected to ' + s.name) }} />}
    </>
  )
}

export function Connect({ old, close, done }: { old: Share | null; close: () => void; done: (s: Share) => void }) {
  const [f, setF] = useState<ShareForm>(old ? { ...old, password: '' } : { kind: 'smb', server: '', folder: '', user: '', password: '' })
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
      </Form>
    </Dialog>
  )
}

function Folder({ share, free }: { share: Share; free: number }) {
  const [path, setPath] = useState<string[]>([])
  return (
    <div class="c box">
      <nav class="r sm" aria-label="Folder" style={{ gap: '4px 8px' }}>{[share.folder || '/', ...path].map((p, i) => i === path.length
        ? <b key={i} aria-current="true" style={{ overflowWrap: 'anywhere' }}>{p}</b>
        : <span key={i} class="r" style={{ gap: '8px' }}><button type="button" class="lk" onClick={() => setPath(path.slice(0, i))}>{p}</button><span class="mut">/</span></span>)}</nav>
      <Contents key={path.join('/')} share={share} at={path.join('/')} free={free} open={(f) => setPath([...path, f])} />
    </div>
  )
}

function Contents({ share, at, free, open }: { share: Share; at: string; free: number; open: (folder: string) => void }) {
  const { data, error, reload } = useGet<ShareFolder>(`/shares/${share.id}/files?path=${encodeURIComponent(at)}`)
  const copy = (m: ShareModel) => async () => {
    const run = async () => {
      await post(`/shares/${share.id}/copy`, { path: at, name: m.name })
      await refresh()
      go('/models/downloads')
    }
    if (!m.refusals_removed) return run()
    ask({ title: 'Copy ' + m.name + '?', text: '', ok: 'Accept and copy', removed: m.repo, run })
  }
  return (
    <>
      {error ? <div class="c"><p class="err" role="alert"><Links text={error} /></p><Btn run={reload}>Try again</Btn></div>
        : !data ? <p class="mut r" role="status"><span class="spin" />Opening the folder</p> : <>
          {data.models.map((m) => (
            <div key={m.name} class="r">
              <div class="grow"><b style={{ overflowWrap: 'anywhere' }}>{m.name}</b> {m.npu && <Chip>NPU helper</Chip>}{m.format === 'loom' && <Chip>Loom</Chip>}{m.refusals_removed && <Chip kind="er">Refusals removed</Chip>}
                <div class="mut sm">{bytes(m.size)} to copy{m.missing > 0 && `. ${bytes(m.missing)} is missing here and comes from Hugging Face`}</div></div>
              {m.here && <Chip kind="ok">Here already, by name and size</Chip>}
              {m.size + m.missing > free ? <span class="sm">Not enough room: {bytes(free)} is free</span>
                : <Btn kind={m.here ? '' : 'p'} busy="Starting" label={'Copy ' + m.name} run={copy(m)}>{m.here ? 'Copy anyway' : 'Copy to this machine'}</Btn>}
            </div>
          ))}
          {data.note && <p class="note"><Links text={data.note} /></p>}
          {data.folders.length > 0 && <ul class="files">{data.folders.map((f) => <li key={f}><button type="button" class="lk" onClick={() => open(f)}>{f}</button></li>)}</ul>}
          {!data.models.length && !data.note && <p class="mut">{data.folders.length ? 'Open the folder that holds the model’s files.' : 'There is no model in this folder.'}</p>}
        </>}
    </>
  )
}
