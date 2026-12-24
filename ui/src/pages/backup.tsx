// Saving every setting in one file, and putting them back.
import { useState } from 'preact/hooks'
import { post, type MissingModel } from '../api'
import { ask, refresh, say } from '../store'
import { Btn, Chip, Dialog, Field, Form } from '../ui'
import { download } from './models'

export function BackupPanel({ name }: { name: string }) {
  const [open, setOpen] = useState<'save' | 'restore' | null>(null)
  return (
    <section class="pn c">
      <div class="r">
        <div class="grow"><h2>Settings backup</h2><p class="mut sm lead">One file with your settings, users, API keys and list of models, locked with a password. The models themselves are not in it, because you can download them again.</p></div>
        <button type="button" class="b" onClick={() => setOpen('restore')}>Restore</button>
        <button type="button" class="b p" onClick={() => setOpen('save')}>Save a backup</button>
      </div>
      {open === 'save' && <Save name={name} close={() => setOpen(null)} />}
      {open === 'restore' && <Restore close={() => setOpen(null)} />}
    </section>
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

function Restore({ close }: { close: () => void }) {
  const [file, setFile] = useState<File | null>(null)
  const [password, setPassword] = useState('')
  const [missing, setMissing] = useState<MissingModel[] | null>(null)
  const run = async () => {
    let content: unknown
    try { content = JSON.parse(await file!.text()) } catch { throw new Error('That isn’t a halOS backup file.') }
    const r = await post<{ missing: MissingModel[] }>('/backup/restore', { password, file: content })
    await refresh()
    if (r.missing.length) return setMissing(r.missing)
    close()
    say('Settings restored')
  }
  if (missing) return (
    <Dialog title="Settings restored" close={close}>
      <p class="mut">These models are not on this machine. Download the ones you want to use again.</p>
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
