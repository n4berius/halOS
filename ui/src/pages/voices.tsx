// Your voices: copies of a voice from a recording, for a voice package that can make them. halOS
// keeps the recording for you alone, and lends it to the engine for one answer at a time.
import { useEffect, useRef, useState } from 'preact/hooks'
import { api, del, get } from '../api'
import type { Voices } from '../api'
import { date } from '../format'
import { ask } from '../store'
import { Dialog, Form } from '../ui'

/** The sound of a file as a WAV: one channel, 16,000 a second. */
export async function asWav(file: File) {
  let sound: AudioBuffer
  try {
    sound = await new OfflineAudioContext(1, 1, 16000).decodeAudioData(await file.arrayBuffer())
  } catch {
    throw new Error('This browser can’t read that file. Choose a WAV file.')
  }
  const channels = Array.from({ length: sound.numberOfChannels }, (_, i) => sound.getChannelData(i))
  const size = 44 + sound.length * 2
  const view = new DataView(new ArrayBuffer(size))
  const text = (at: number, s: string) => [...s].forEach((c, i) => view.setUint8(at + i, c.charCodeAt(0)))
  text(0, 'RIFF'); view.setUint32(4, size - 8, true); text(8, 'WAVEfmt '); view.setUint32(16, 16, true)
  view.setUint16(20, 1, true); view.setUint16(22, 1, true); view.setUint32(24, sound.sampleRate, true); view.setUint32(28, sound.sampleRate * 2, true)
  view.setUint16(32, 2, true); view.setUint16(34, 16, true); text(36, 'data'); view.setUint32(40, size - 44, true)
  for (let i = 0; i < sound.length; i++) {
    const v = channels.reduce((sum, c) => sum + c[i], 0) / channels.length
    view.setInt16(44 + i * 2, Math.max(-1, Math.min(1, v)) * 32767, true)
  }
  return new File([view.buffer], 'recording.wav', { type: 'audio/wav' })
}

/** A browser gives its microphone only to a page that came over HTTPS. */
export const canRecord = () => window.isSecureContext && !!navigator.mediaDevices?.getUserMedia && 'MediaRecorder' in window

const base64 = (file: Blob) => new Promise<string>((done, failed) => {
  const reader = new FileReader()
  reader.onload = () => done(String(reader.result).split(',')[1])
  reader.onerror = () => failed(new Error('The recording couldn’t be read.'))
  reader.readAsDataURL(file)
})

export function useVoices(on: boolean) {
  const [voices, set] = useState<Voices | null>(null)
  const load = () => get<Voices>('/voices').then(set, () => set(null))
  useEffect(() => { if (on) load() }, [on])
  return { voices, load }
}

export function YourVoices({ voices, load }: { voices: Voices; load: () => unknown }) {
  const [adding, setAdding] = useState(false)
  const [playing, setPlaying] = useState('')
  return (
    <section class="pn c">
      <div class="r">
        <h2 class="grow">Your voices</h2>
        <button type="button" class="b" disabled={voices.voices.length >= voices.most} onClick={() => setAdding(true)}>Add a voice</button>
      </div>
      <p class="mut sm">{voices.voices.length
        ? 'Other people who sign in here can’t see or use these. halOS keeps the recordings on this machine until you remove them.'
        : 'Add a short recording of someone speaking, and this model reads text in that voice. Other people who sign in here can’t see or use it.'}</p>
      {voices.voices.length > 0 && <div class="rows">{voices.voices.map((v) => (
        <div key={v.id} class="c">
          <b class="clip">{v.name}</b>
          <span class="mut sm">{v.seconds} seconds, added {date(v.added)}</span>
          {playing === v.id && <audio controls autoplay src={'/api/voices/' + v.id + '/sound'} aria-label={'Recording of ' + v.name} />}
          <div class="r">
            <button type="button" class="b" aria-label={'Play recording of ' + v.name} onClick={() => setPlaying(playing === v.id ? '' : v.id)}>{playing === v.id ? 'Hide recording' : 'Play recording'}</button>
            <button type="button" class="b d" aria-label={'Remove ' + v.name} onClick={() => ask({ title: 'Remove ' + v.name + '?', text: 'halOS deletes the recording. Speech you already made stays.', ok: 'Remove', danger: true, run: async () => { await del('/voices/' + v.id); await load() } })}>Remove</button>
          </div>
        </div>
      ))}</div>}
      {adding && <Add close={() => setAdding(false)} added={load} />}
    </section>
  )
}

function Add({ close, added }: { close: () => void; added: () => unknown }) {
  const [name, setName] = useState('')
  const [words, setWords] = useState('')
  const [allowed, setAllowed] = useState(false)
  const [sound, setSound] = useState<{ file: File; from: string; seconds: number } | null>(null)
  const [recording, setRecording] = useState(false)
  const [error, setError] = useState('')
  const picker = useRef<HTMLInputElement>(null)
  const recorder = useRef<MediaRecorder | null>(null)
  // The microphone is let go with the dialog.
  useEffect(() => () => { const r = recorder.current; recorder.current = null; r?.stop() }, [])

  const take = async (file: File, from: string) => {
    setError('')
    setSound(null)
    try {
      const wav = await asWav(file)
      const seconds = (wav.size - 44) / 32000
      if (seconds > 30.7) throw new Error('That is ' + Math.round(seconds) + ' seconds long. Use at most 30 seconds.')
      if (seconds < 2) throw new Error('That is too short. Use at least 2 seconds of speech. 5 or more copies better.')
      setSound({ file: wav, from, seconds: Math.round(seconds) })
    } catch (e) {
      setError((e as Error).message)
    }
  }

  const record = async () => {
    setError('')
    try {
      const stream = await navigator.mediaDevices.getUserMedia({ audio: true })
      const parts: Blob[] = []
      const r = new MediaRecorder(stream)
      r.ondataavailable = (e) => parts.push(e.data)
      r.onstop = () => {
        stream.getTracks().forEach((t) => t.stop())
        if (recorder.current !== r) return
        recorder.current = null
        setRecording(false)
        take(new File(parts, 'recording', { type: r.mimeType }), 'What you recorded')
      }
      recorder.current = r
      r.start()
      setSound(null)
      setRecording(true)
    } catch {
      setError('The browser didn’t give halOS the microphone.')
    }
  }

  return (
    <Dialog title="Add a voice" close={close}>
      <Form ok="Save voice" busy="Saving" disabled={!name.trim() || !sound || !allowed} onCancel={close} run={async () => {
        await api('POST', '/voices', { name, words, allowed, sound: await base64(sound!.file) })
        await added()
        close()
      }}>
        <label class="f">Name<input class="in" maxLength={40} required value={name} onInput={(e) => setName(e.currentTarget.value)} /></label>
        <p>Use 5 to 30 seconds of one person speaking, with no music or noise.</p>
        <input ref={picker} type="file" accept="audio/*,video/*" hidden onChange={(e) => { const f = e.currentTarget.files?.[0]; if (f) take(f, f.name); e.currentTarget.value = '' }} />
        <div class="r">
          <button type="button" class="b" disabled={recording} onClick={() => picker.current?.click()}>Choose a file</button>
          {canRecord() && (recording
            ? <button type="button" class="b d" onClick={() => recorder.current?.stop()}>Stop recording</button>
            : <button type="button" class="b" onClick={record}>Record</button>)}
        </div>
        <p class="mut sm" role="status">{recording ? 'Recording…' : sound ? <span class="clip">{sound.from}, {sound.seconds} seconds</span> : 'No recording yet.'}</p>
        {!canRecord() && <p class="mut sm">To record here, open halOS over HTTPS. Choosing a file works without it.</p>}
        {error && <p class="err" role="alert">{error}</p>}
        <label class="f">What the recording says (optional)<textarea class="in" rows={3} maxLength={600} placeholder="Type the words for a closer copy" value={words} onInput={(e) => setWords(e.currentTarget.value)} /></label>
        <label class="radio"><input type="checkbox" checked={allowed} onChange={(e) => setAllowed(e.currentTarget.checked)} /><span>This is my own voice, or this person gave me permission to copy it.</span></label>
      </Form>
    </Dialog>
  )
}
