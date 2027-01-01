// A spoken conversation, made of what halOS already has: the microphone is written down when the person
// pauses, the text goes to the chat model, and its reply is read aloud a sentence at a time.
export type Phase = 'starting' | 'listening' | 'writing' | 'answering' | 'failed'

export interface Doors {
  write: (recording: Blob) => Promise<string> // what a recording says
  read: (text: string) => Promise<Blob> // the text, spoken
  send: (text: string, heard: (all: string, done: boolean, error?: string) => void) => Promise<void> // to the chat
  stop: () => void // the reply being written
  changed: () => void
}

const TICK = 50
const STARTS = 150 // this long above the noise is somebody speaking
const ENDS = 900 // and this long below it, they are done
const INTERRUPTS = 300 // longer to speak over an answer: a click or an echo shouldn't stop it
const LONGEST = 60_000
/** With nothing said, the recording starts again, so that it doesn't grow. */
const IDLE = 10_000

/** Where the next piece to read ends, after `from`: a sentence or a line. 0 while there is none yet. */
export function pieceEnd(text: string, from: number, done: boolean) {
  const marks = /[.!?…]+["'’”)\]]*(?=\s)|[。！？]|\n/g
  marks.lastIndex = from
  for (let m = marks.exec(text); m; m = marks.exec(text)) {
    const end = m.index + m[0].length
    // Very short ones ("Sure.", "1.") go with what follows, and code is not cut in the middle.
    if (text.slice(from, end).trim().length >= 12 && text.slice(0, end).split('```').length % 2) return end
  }
  return done && text.length > from ? text.length : 0
}

/** What is said of a piece of a reply: without the marks that are only for the eyes. */
export const spokenWords = (text: string) => text
  .replace(/```[\s\S]*?(```|$)/g, ' I put the code in the chat. ')
  .replace(/!?\[([^\]]*)\]\([^)]*\)/g, '$1')
  .replace(/https?:\/\/\S+/g, 'a link')
  .replace(/^\s*([#>]+|[-*+]|\|?[-:| ]{3,}\|?)\s*/gm, '')
  .replace(/[*`|~]|(?<![\p{L}\p{N}])_|_(?![\p{L}\p{N}])/gu, ' ')
  .replace(/\s+/g, ' ')
  .trim()

export class Session {
  phase: Phase = 'starting'
  muted = false
  note = '' // what went wrong, or that nothing was heard
  level = 0 // how loud it is now, 0 to 1: for the bars
  private doors: Doors
  private audio: HTMLAudioElement
  private context: AudioContext
  private stream?: MediaStream
  private analyser?: AnalyserNode
  private recorder?: MediaRecorder
  private chunks: Blob[] = []
  private timer = 0
  private over = false
  private turn = 0 // goes up when what was on the way is no longer wanted
  private since = 0 // when the recording or the phase began
  private loud = 0
  private quiet = 0
  private spoke = false
  private held = '' // said before a pause that turned out not to be the end
  private floor = 0.01
  private quieten = () => {}

  constructor(doors: Doors, audio: HTMLAudioElement, context: AudioContext) {
    this.doors = doors
    this.audio = audio
    this.context = context
  }

  async start() {
    try {
      const stream = await navigator.mediaDevices.getUserMedia({ audio: { echoCancellation: true, noiseSuppression: true, autoGainControl: true } })
      if (this.over) return stream.getTracks().forEach((t) => t.stop())
      this.stream = stream
      await this.context.resume()
      this.analyser = this.context.createAnalyser()
      this.analyser.fftSize = 2048
      this.context.createMediaStreamSource(stream).connect(this.analyser)
      this.listen()
      this.timer = window.setInterval(() => this.tick(), TICK)
    } catch (x) {
      const name = (x as Error).name
      this.fail(name === 'NotAllowedError' ? 'The browser didn’t let halOS use the microphone. Allow it in the browser’s settings for this page, then try again.'
        : name === 'NotFoundError' ? 'No microphone was found.' : 'The microphone couldn’t be opened.')
    }
  }

  end() {
    this.over = true
    this.turn++
    clearInterval(this.timer)
    this.quieten()
    this.stopRecorder()
    this.stream?.getTracks().forEach((t) => t.stop())
    void this.context.close().catch(() => {})
  }

  mute() {
    this.muted = !this.muted
    this.stream?.getAudioTracks().forEach((t) => { t.enabled = !this.muted })
    if (this.phase === 'listening') this.listen()
    else this.doors.changed()
  }

  /** The person wants no more of this answer. */
  hush() {
    this.turn++
    this.quieten()
    this.doors.stop()
    this.listen()
  }

  /** Another chat is on the page: nothing of the last one is said any more. */
  leave() {
    if (this.phase !== 'writing' && this.phase !== 'answering') return
    this.turn++
    this.quieten()
    this.listen()
  }

  private fail(why: string) {
    this.note = why
    this.go('failed')
  }

  private go(phase: Phase) {
    this.phase = phase
    this.doors.changed()
  }

  private record() {
    this.stopRecorder()
    if (!this.stream) return
    const chunks: Blob[] = (this.chunks = [])
    this.recorder = new MediaRecorder(this.stream)
    this.recorder.ondataavailable = (e) => chunks.push(e.data)
    this.recorder.start()
    this.since = performance.now()
  }

  private stopRecorder() {
    if (this.recorder && this.recorder.state !== 'inactive') this.recorder.stop()
    this.recorder = undefined
  }

  /** The recording so far. A new one starts at once, so that nothing said meanwhile is lost. */
  private cut() {
    const old = this.recorder, chunks = this.chunks
    this.recorder = undefined
    const done = new Promise<Blob>((ready) => {
      if (!old || old.state === 'inactive') return ready(new Blob(chunks))
      old.onstop = () => ready(new Blob(chunks, { type: old.mimeType }))
      old.stop()
    })
    this.record()
    return done
  }

  private listen() {
    this.loud = this.quiet = 0
    this.spoke = false
    this.held = ''
    this.record()
    this.go('listening')
  }

  private tick() {
    const a = this.analyser
    if (!a) return
    const wave = new Float32Array(a.fftSize)
    a.getFloatTimeDomainData(wave)
    const now = Math.sqrt(wave.reduce((sum, v) => sum + v * v, 0) / wave.length)
    this.level = Math.min(1, now * 12)
    if (this.muted || this.phase === 'starting' || this.phase === 'failed') return this.doors.changed()
    // The noise of the room: down at once, up slowly.
    this.floor = now < this.floor ? now : this.floor + (now - this.floor) * 0.002
    const loud = now > Math.max(0.015, this.floor * 3.5) * (this.audio.paused ? 1 : 2)
    const waited = performance.now() - this.since
    if (loud) { this.loud += TICK; this.quiet = 0 } else { this.quiet += TICK; if (this.phase !== 'listening' || !this.spoke) this.loud = 0 }
    if (this.phase === 'listening') {
      if (this.loud >= STARTS) { this.spoke = true; this.note = '' }
      if (this.spoke && (this.quiet >= ENDS || waited >= LONGEST)) void this.finish()
      else if (!this.spoke && !loud && waited >= IDLE) this.record()
    } else if (this.phase === 'writing') {
      if (this.loud >= STARTS) this.spoke = true
    } else if (this.loud >= INTERRUPTS) {
      // Talking over the answer: it stops, and what is being said is the next message.
      this.turn++
      this.quieten()
      this.doors.stop()
      this.spoke = true
      this.held = ''
      this.go('listening')
      return
    } else if (!this.loud && waited >= 3000) this.record()
    this.doors.changed()
  }

  private async finish() {
    const turn = ++this.turn
    const recording = this.cut()
    this.loud = 0
    this.spoke = false
    this.go('writing')
    let text = ''
    try { text = (await this.doors.write(await recording)).trim() }
    catch (x) { if (turn !== this.turn) return; this.note = (x as Error).message }
    if (turn !== this.turn) return
    const all = [this.held, text].filter(Boolean).join(' ')
    // They went on talking: answer when they are done, with all of it.
    if (this.spoke) { this.held = all; this.quiet = 0; return this.go('listening') }
    if (!all) { this.note ||= 'I didn’t catch that.'; return this.listen() }
    this.held = ''
    this.note = ''
    this.answer(all, turn)
  }

  private answer(text: string, turn: number) {
    this.go('answering')
    let from = 0
    let made: Promise<unknown> = Promise.resolve()
    let played: Promise<unknown> = Promise.resolve()
    const say = (words: string) => {
      // One at a time: halOS makes them one at a time anyway.
      const sound = made.then(() => turn === this.turn ? this.doors.read(words) : null)
      made = sound.catch(() => {})
      played = played.then(() => sound).then((s) => s && turn === this.turn ? this.play(s) : undefined).catch((x) => { if (turn === this.turn) { this.note = (x as Error).message; this.doors.changed() } })
    }
    const over = () => void played.then(() => { if (turn === this.turn && !this.over) this.listen() })
    void this.doors.send(text, (all, done, error) => {
      if (turn !== this.turn) return
      for (let end = pieceEnd(all, from, done); end; end = pieceEnd(all, from, done)) {
        const words = spokenWords(all.slice(from, end))
        from = end
        if (words) say(words)
      }
      if (error) this.note = error
      if (done) over()
    }).catch((x) => { if (turn === this.turn) { this.note = (x as Error).message; over() } })
  }

  private play(sound: Blob) {
    return new Promise<void>((done, failed) => {
      const url = URL.createObjectURL(sound)
      const end = () => { this.quieten = () => {}; this.audio.onended = null; URL.revokeObjectURL(url); done() }
      this.quieten = () => { this.audio.pause(); end() }
      this.audio.onended = end
      this.audio.src = url
      this.audio.play().catch(() => { end(); failed(new Error('This browser didn’t play the answer. Press End, then the microphone again.')) })
    })
  }
}
