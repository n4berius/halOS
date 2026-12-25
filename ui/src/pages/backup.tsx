// Saving every setting in one file, and putting them back.
import { useState } from 'preact/hooks'
import { del, post, put, type AutoBackup, type AutoBackupForm, type MissingModel, type Share } from '../api'
import { ago } from '../format'
import { ask, refresh, say, useGet } from '../store'
import { Btn, Chip, Dialog, Field, Form, Wait } from '../ui'
import { download } from './models'
import { Connect } from './shares'

export function BackupPanel({ name }: { name: string }) {
  const [open, setOpen] = useState<'save' | 'restore' | null>(null)
  return (
    <section class="pn c" data-tour="backup">
      <div class="r">
        <div class="grow"><h2>Settings backup</h2><p class="mut sm lead">One file with your settings, users, API keys and list of models, locked with a password. Models are not in it, because you can download them again. Chats aren’t either.</p></div>
        <div class="r">
          <button type="button" class="b" onClick={() => setOpen('restore')}>Restore</button>
          <button type="button" class="b p" onClick={() => setOpen('save')}>Save a backup</button>
        </div>
      </div>
      {open === 'save' && <Save name={name} close={() => setOpen(null)} />}
      {open === 'restore' && <Restore close={() => setOpen(null)} />}
    </section>
  )
}

/** Backups that go to a share by themselves. */
export function AutoBackupPanel() {
  const { data: got, error, reload } = useGet<AutoBackup | { share: '' }>('/backup/auto', '', 30000)
  const [open, setOpen] = useState(false)
  if (!got) return <Wait error={error} retry={reload} />
  const data = 'keep' in got ? got : null
  return (
    <section class="pn c">
      <div class="r">
        <div class="grow">
          <div class="r"><h2>Automatic backups</h2>{data && (data.error ? <Chip kind="er">Failed</Chip> : <Chip kind="ok">On</Chip>)}</div>
          <p class="mut sm lead">{data ? `${data.weekly ? 'Every week' : 'Every day'} to ${data.share_name}${data.folder && ', folder ' + data.folder}. The newest ${data.keep} stay.` : 'Saves the same file to a NAS or another computer by itself, over SMB or NFS.'}</p>
          {data && <p class="mut sm">Last saved: {ago(data.last)}</p>}
        </div>
        <div class="r">
          {data && <Btn busy="Saving" run={async () => { try { await post('/backup/auto/run'); say('Backup saved') } finally { reload() } }}>Save one now</Btn>}
          <button type="button" class={data ? 'b' : 'b p'} onClick={() => setOpen(true)}>{data ? 'Change' : 'Set up'}</button>
          {data && <button type="button" class="b d" onClick={() => ask({ title: 'Turn off automatic backups?', text: 'The files that are on the share stay there.', ok: 'Turn off', danger: true, run: async () => { await del('/backup/auto'); reload() } })}>Turn off</button>}
        </div>
      </div>
      {data?.error && <p class="err sm">{data.error}</p>}
      {open && <Auto old={data} close={() => setOpen(false)} done={() => { setOpen(false); reload(); refresh(); say('The first backup is saved') }} />}
    </section>
  )
}

function Auto({ old, close, done }: { old: AutoBackup | null; close: () => void; done: () => void }) {
  const shares = useGet<Share[]>('/shares')
  const [f, setF] = useState<AutoBackupForm>({ share: old?.share ?? '', folder: old?.folder ?? '', weekly: old?.weekly ?? false, keep: old?.keep ?? 14, password: '' })
  const [again, setAgain] = useState('')
  const [adding, setAdding] = useState(false)
  if (!shares.data) return <Dialog title="Automatic backups" close={close}><Wait error={shares.error} retry={shares.reload} /></Dialog>
  if (adding || !shares.data.length) return <Connect old={null} close={() => adding ? setAdding(false) : close()} done={(s) => { setF({ ...f, share: s.id }); setAdding(false); shares.reload() }} />
  const share = shares.data.some((s) => s.id === f.share) ? f.share : shares.data[0].id
  const run = async () => {
    if (f.password !== again) throw new Error('The two passwords don’t match.')
    await put('/backup/auto', { ...f, share })
    done()
  }
  return (
    <Dialog title="Automatic backups" close={close}>
      <p class="mut">halOS saves a first backup now, to check that it works. You need the password to restore one, so keep it somewhere else than on this machine.</p>
      <Form ok="Save" busy="Saving the first backup" run={run} onCancel={close}>
        <label class="c" style={{ gap: '6px' }}><b>Share</b><select class="in" value={share} onChange={(e) => setF({ ...f, share: e.currentTarget.value })}>{shares.data.map((s) => <option key={s.id} value={s.id}>{s.name}</option>)}</select></label>
        <button type="button" class="b" onClick={() => setAdding(true)}>Connect another share</button>
        <Field label="Folder in the share" value={f.folder} set={(folder) => setF({ ...f, folder })} help="It has to exist already. Leave it empty for the top of the share." required={false} />
        <label class="c" style={{ gap: '6px' }}><b>How often</b><select class="in" value={f.weekly ? 'week' : 'day'} onChange={(e) => setF({ ...f, weekly: e.currentTarget.value === 'week' })}><option value="day">Every day</option><option value="week">Every week</option></select></label>
        <label class="c" style={{ gap: '6px' }}><b>Backups to keep</b><select class="in" value={String(f.keep)} onChange={(e) => setF({ ...f, keep: Number(e.currentTarget.value) })}>{[...new Set([7, 14, 30, 90, f.keep])].sort((a, b) => a - b).map((n) => <option key={n} value={n}>The newest {n}</option>)}</select></label>
        <Field label="Password for the backups" type="password" auto="new-password" min={old ? undefined : 8} required={!old} value={f.password} set={(password) => setF({ ...f, password })} help={old ? 'Leave it empty to keep the one you chose.' : 'At least 8 characters.'} />
        <Field label="The same password again" type="password" auto="new-password" required={!old} value={again} set={setAgain} />
      </Form>
    </Dialog>
  )
}

function Save({ name, close }: { name: string; close: () => void }) {
  const [password, setPassword] = useState('')
  const [again, setAgain] = useState('')
  const run = async () => {
    if (password !== again) throw new Error('The two passwords don’t match.')
    const file = await post('/backup', { password })
    const url = URL.createObjectURL(new Blob([JSON.stringify(file)], { type: 'application/json' }))
    const a = document.createElement('a')
    a.href = url
    a.download = `${name}-settings-${new Date().toLocaleDateString('sv')}.json`
    a.click()
    setTimeout(() => URL.revokeObjectURL(url), 60000)
    close()
    say('Backup saved to your downloads')
  }
  return (
    <Dialog title="Save a settings backup" close={close}>
      <p class="mut">Choose a password for this file. Without it nobody can open the backup, and halOS can’t recover it.</p>
      <Form ok="Save" busy="Saving" run={run} onCancel={close}>
        <Field label="Password for the backup" type="password" auto="new-password" min={8} value={password} set={setPassword} help="At least 8 characters." focus />
        <Field label="The same password again" type="password" auto="new-password" min={8} value={again} set={setAgain} />
      </Form>
    </Dialog>
  )
}

/** An engine version of a backup that wasn't put back. */
interface SkippedEngine { id: string; name: string; version: string }

function Restore({ close }: { close: () => void }) {
  const [file, setFile] = useState<File | null>(null)
  const [password, setPassword] = useState('')
  const [missing, setMissing] = useState<MissingModel[] | null>(null)
  const [skipped, setSkipped] = useState<SkippedEngine[]>([])
  const run = async () => {
    let content: unknown
    try { content = JSON.parse(await file!.text()) } catch { throw new Error('That isn’t a halOS backup file.') }
    const r = await post<{ missing: MissingModel[]; skipped_engines?: SkippedEngine[] }>('/backup/restore', { password, file: content })
    await refresh()
    setSkipped(r.skipped_engines ?? [])
    if (r.missing.length || r.skipped_engines?.length) return setMissing(r.missing)
    close()
    say('Settings restored')
  }
  if (missing) return (
    <Dialog title="Settings restored" close={close}>
      {skipped.length > 0 && <p class="mut">{skipped.map((e) => `${e.name} ${e.version}`).join(', ')} from the backup was left out: the backup doesn’t show that halOS’s maker approved {skipped.length > 1 ? 'these engine versions' : 'this engine version'}. This machine keeps the version it has. Look for a newer one under Updates.</p>}
      {missing.length > 0 && <p class="mut">These models are not on this machine. Download the ones you want to use again.</p>}
      <div class="rows">{missing.map((m) => <Missing key={m.id} {...m} />)}</div>
      <div class="r end"><button type="button" class="b p" onClick={close}>Done</button></div>
    </Dialog>
  )
  return (
    <Dialog title="Restore settings" close={close}>
      <p class="mut">This replaces the settings, users and API keys here, and other people have to sign in again. Your models and the halos_admin password stay. The engine stops, then starts again if its model is here.</p>
      <Form ok="Restore" busy="Restoring" danger disabled={!file} run={run} onCancel={close}>
        <label class="f">Backup file<input class="in" type="file" accept=".json,application/json" required onChange={(e) => setFile(e.currentTarget.files?.[0] ?? null)} /></label>
        <Field label="Password of the backup" type="password" value={password} set={setPassword} />
      </Form>
    </Dialog>
  )
}

function Missing({ id, name, repo, refusals_removed }: MissingModel) {
  const [started, setStarted] = useState(false)
  const run = async () => { await download({ catalog: id }, false); setStarted(true) }
  const begin = async () => refusals_removed ? ask({ title: 'Download ' + name + '?', text: '', ok: 'Accept and download', removed: repo, run }) : run()
  return <div class="r"><b class="fill">{name}</b>{refusals_removed && <Chip kind="er">Refusals removed</Chip>}{started ? <span class="mut">Downloading</span> : <Btn busy="Starting" label={'Download ' + name} run={begin}>Download</Btn>}</div>
}
