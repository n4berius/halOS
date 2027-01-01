// The contract between the web UI and halosd. Every route is under /api, takes and returns JSON, and
// uses the session cookie set by /api/login. An error is a non-2xx status with { error: "plain sentence
// that can be shown to the user as it is" }. A 401 means: go back to the sign-in page.
// Sizes are bytes unless the name ends in _gib. Times are Unix seconds.

import type { Quote } from './money'

export type Role = 'admin' | 'user'

// GET /api/session (never 401)
export interface Session {
  // setup: halos_admin has no password yet. locked: the encrypted settings need the recovery key first
  state: 'setup' | 'locked' | 'signed_out' | 'ready'
  open: boolean // halOS isn't installed and has no password: everybody is signed in as halos_admin
  passkey_at: string | null // the https address where passkeys work, if anybody has one
  version: string
  hostname: string
  user?: { name: string; role: Role }
  // For halos_admin only. due: the first sign-in, so the tour starts. offer: a machine from before the tour
  tour?: 'due' | 'offer' | 'done'
  works_for: string | null // this machine is a worker of that one
  nexus: string | null // halOS Nexus manages this machine: its name, or empty before signing in
  machines: boolean // adding machines is turned on
}
// The machine at work, for the sign-in page. No sign-in needed.
// GET /api/glance -> Glance     GET, PUT /api/glance/show {show} (admin)
export type Glance = { shown: false } | {
  shown: true
  state: 'ready' | 'loading' | 'asleep' | 'off'
  model: string | null
  size: number | null // billions of parameters, where halOS knows
  tps: number | null // null: the engine doesn't say
  running: number | null
  waiting: number | null
  folding: boolean // Folding@home works
}
export interface GlanceShow { show: 'local' | 'everyone' | 'nobody' }
// Other machines (admin; turning on, joining, adding, removing and leaving: halos_admin)
// GET /api/pool -> Pool     PUT /api/pool {on} -> Pool
// POST /api/pool/join -> Pool (with a code)     DELETE /api/pool/join -> Pool
// POST /api/pool/workers {address, code} -> Pool     DELETE /api/pool/workers/{id} -> Pool
// POST /api/pool/leave {password} -> Pool     on a worker
// PUT  /api/pool/workers/{id} {address} -> Pool     when a worker got a new one
// ANY  /api/pool/workers/{id}/do/{path}: the worker's own /api/{path}, for the few paths it allows
export interface Pool {
  on: boolean
  works_for: string | null
  nexus: string | null // connected to halOS Nexus of this name, and still serving its own people
  code: string | null // waiting for a lead or for halOS Nexus
  code_for_nexus: boolean
  closed: boolean // halOS Nexus passes on what this machine downloads
  lead_address: string | null // on a worker: where its lead may call from
  new_address: string | null // the lead called from somewhere else. POST /api/pool/allow {address} -> Pool
  workers: Machine[]
}
export interface Machine {
  id: string
  name: string
  address: string
  online: boolean
  needs_update: boolean
  version: string
  engine: string | null
  model: string | null
  model_name: string
  state: string
  watts: number | null
  requests: number
}
// POST /api/tour/done                   -> {}        halos_admin skipped or finished the tour
// POST /api/setup {password}            -> Session   only while halos_admin has no password, signs in
// POST /api/login {name, password, code?} -> Session, or {code_needed: true} when the account wants a code too.
//        An account with a passkey that works gets the same 401 as for a wrong password.
// POST /api/login/passkey -> {id, options}   POST /api/login/passkey/finish {id, credential} -> Session
// POST /api/unlock {key}                -> Session   only while locked
// POST /api/logout                      -> {}
// POST /api/me/password {current, password} -> {}

// GET  /api/me/factors -> Factors
// POST /api/me/passkeys {password} -> {id, options}   POST /api/me/passkeys/finish {id, name, credential} -> {}
// POST /api/me/passkeys/{id}/remove {password} -> {}
// POST /api/me/totp {password} -> NewTotp   POST /api/me/totp/finish {id, code} -> {recovery: string[]}, or
//        {wrong: true, id, time} with a new id for the next try
// POST /api/me/totp/remove {password} -> {}
export interface Passkey {
  id: string
  name: string
  created: number
  last_used: number | null
  site: string // the name of the machine it was made for
  works: boolean // HTTPS is on for that name
}
export interface Factors {
  passkeys: Passkey[]
  https: string | null // where passkeys work. null: HTTPS is off
  totp: boolean
  recovery_left: number
}
export interface NewTotp {
  id: string
  secret: string
  address: string
  picture: string // SVG
  time: number
}

// GET /api/overview: everything that changes by itself. Poll every 2 seconds. For role "user", jobs and alerts are empty.
/** An option of a model. `into`: where in the request it goes, when not at the top. */
export interface MakerField {
  key: string; label: string
  kind: 'choice' | 'language' | 'number' | 'text' | 'long' | 'fixed'
  choices?: (string | [string | number, string])[]
  default?: string | number; placeholder?: string; min?: number; max?: number
  into?: 'options' | 'input'; after?: string; always?: boolean
}
/** A model that is ready for a job, with its engine. See crates/halosd/src/addons/makes.json. */
export interface Maker {
  job: 'pictures' | 'music' | 'sounds' | 'speak' | 'transcribe' | 'mesh'
  engine: string; engine_name: string
  how: 'beside' | 'instead' | 'npu'
  id: string; name: string
  fields?: MakerField[]
  longest?: number // the most letters of text
  clones?: boolean // it can speak in a voice copied from a recording: see Voices
  wav?: boolean // it reads only WAV recordings
  sizes?: string[]; custom?: boolean; new_pictures?: boolean; changes?: boolean // pictures
  loaded?: boolean; views?: boolean; back?: { engine: string; id: string; name: string } // 3D models: whether the engine is set to it, whether it takes several pictures, and the chat model before it
}

// GET /api/voices -> Voices: the signed-in person's own, and nobody else's.
// POST /api/voices {name, words, allowed, sound: WAV in base64, one channel at 16,000} -> Voice
// GET /api/voices/{id}/sound -> the recording     DELETE /api/voices/{id} -> {}
export interface Voice {
  id: string; name: string
  seconds: number; added: number
  words: boolean // what the recording says was typed
}
export interface Voices { voices: Voice[]; most: number }

export interface Going { name: string; what: string; page: string; part: number | null /* how far it is, 0 to 1 */ }

// POST /api/update-check {back} -> {}     back: to the version before. Otherwise: keep the update
/** The short test after a model or engine update. */
export interface UpdateCheck {
  state: 'waiting' | 'checking' | 'same' | 'worse' | 'unknown'
  model: string // its name
  update: string // what was updated, such as "Halogen 0.27.0 to 0.27.1"
  back_to: string | null // what "Go back" brings back. null: there is nothing to go back to
  why: string // unknown: why there is nothing to compare
  rows: { label: string; unit: string; before: number; now: number; of: number | null; worse: boolean }[]
}

export interface Overview {
  engines: EngineSummary[]
  core: { model: string | null; size: number | null } // the model as the core on a new chat draws it
  folding: boolean // Folding@home works right now
  going: Going[] // what goes on beside the chat: an admin's machine, and what is made for you
  failed_start: FailedStart | null // admins
  update_check: UpdateCheck | null // admins
  audio: { id: string; name: string; makes: Makes; engine?: string }[] // the models that are ready: audio.cpp's, and with `engine` the package that engine is set to run
  sound_engine: SoundEngine
  images: { id: string; name: string; new_pictures: boolean; changes: boolean }[] // the models ready to make pictures
  picture_engine: SoundEngine // stable-diffusion.cpp, in the same form
  comfyui: boolean // admins only: there is a ComfyUI to offer
  makers: Maker[] // what can be chosen on the pages that make something, the one to take first
  jobs: Job[] // running and paused first, then the most recent finished ones
  alerts: Alert[]
  now: Metrics | null
  engine_now: EngineNow | null // admin; null while no engine runs
  own: { name: string; memory: number; cpu: number /* percent of the whole processor */ }[] // what halOS uses beside the engine (admin)
  restarting: boolean // into an update, or back from one
  version: string // of halOS. Another one than before: this page is of an earlier version
  nexus: string | null // halOS Nexus manages this machine: its name
  me: string // who is signed in. Another than the page's: someone else signed in since, in another tab
  system_drive?: { total: number; free: number } | null // admin: the drive the engines are on
  bench_tools?: { disk: number } | null // admin: the benchmarks' programs, while they are on the drive
}
export type EngineState =
  | 'not_set_up' // no model chosen yet
  | 'stopped'
  | 'installing' // the container image is downloading
  | 'starting' // container runs, model is loading
  | 'running' // answers requests
  | 'asleep' // stopped because nobody used it; the next request to /v1 starts it and waits
  | 'failed' // see message
/** What a model makes, when that isn't text. */
export type Makes = 'Music' | 'Sound effects' | 'Read aloud' | 'Transcription' | '3D models'
// audio.cpp. Not one of `engines`: it can't take the chat model's place, and starts by itself.
export interface SoundEngine {
  name: string
  about: string
  version: string
  issues_url: string
  state: 'no_model' | 'downloading' | 'ready' | 'busy' // busy: a sound is being made
  installed: boolean // its program is on the system drive
  uninstalled: boolean // an admin took it off: nothing downloads it by itself
  disk: number // bytes its versions take, at most
  installing: boolean // Install was pressed and it is on its way
  install_error: string // why the last install failed, or empty
}
// GET /api/audio: the models that make audio. They run beside the chat model, in audio.cpp.
export interface AudioModel {
  id: string // also what apps send as "model" to /v1/audio/speech
  name: string
  makes: Makes
  about: string
  download: number
  memory: number // about what it takes while it makes something
  state: 'available' | 'downloading' | 'installed'
  terms: string | null // the repository whose terms have to be accepted first
}
// GET /api/audio/progress -> AudioProgress   how far the sound on the way is
export interface AudioProgress {
  making: { elapsed: number; expected: number; learned: boolean } | null // the signed-in user's own
  waiting: boolean // somebody else's is being made
}
export interface AudioModels { models: AudioModel[]; engine_download: number /* 0 once the program is here */; packages: string | null /* the engine that can also make sounds itself, from a package */ }
// GET /api/images: the models that make pictures. They run beside the chat model, in stable-diffusion.cpp.
export interface PictureModel {
  id: string // also what apps send as "model" to /v1/images/generations
  name: string
  about: string
  new_pictures: boolean // it makes pictures from a description alone
  changes: boolean // it can change a picture it is given
  download: number
  memory: number // about what it takes while it makes something
  state: 'available' | 'downloading' | 'installed'
}
export interface PictureModels { models: PictureModel[]; engine_download: number /* 0 once the program is here */ }
export interface EngineSummary {
  id: string // "halogen"
  name: string
  description: string
  version: string // image tag, "0.24.1"
  issues_url: string // the engine project's issues on GitHub, or empty
  /** New and not proven here. */
  experimental: boolean
  /** It can run models that make audio. */
  audio: boolean
  state: EngineState
  active: boolean // set to run; only one engine is at a time
  message: string // progress or the reason it failed, in plain words; may be empty
  go_back: { model: string; engine: string } | null // admins, after a failed start: what ran last (POST /engines/{id}/go-back)
  // accepted: an admin has read the warning about removed refusals and takes responsibility
  model: { id: string; name: string; repo: string; refusals_removed: boolean; accepted: { by?: string; at: number } | null; makes: Makes | null } | null // by is for admins
  model_name: string // the id apps send as "model"
  images: boolean // the model reads pictures sent along
  images_off: boolean // it doesn't, and the engine has a setting that turns reading them on
  context: number | null // the most tokens one conversation can hold; null while nothing runs
  since: number | null // running or asleep
  load_seconds: number | null // how long this model's last start took
  installed: boolean // its container is on the system drive
  disk: number // bytes its versions take, at most (they can share parts)
  installing: boolean // Install was pressed and it is on its way
  install_error: string // why the last install failed, or empty
}
export interface Job {
  id: string
  kind: 'model' | 'image'
  engine?: string | null // for an "image": the engine or add-on it is for
  title: string
  state: 'running' | 'paused' | 'done' | 'failed' | 'cancelled'
  done: number
  total: number // 0 when unknown
  rate: number // bytes per second
  message: string // e.g. "Checking files", or the error
  copy?: boolean // to or from a share, not a download
  share?: string | null // the share it copies to or from
  sends?: string | null // the model on its way to the share
  fetches?: { path: string; name: string } | null // the one on its way from it
  model?: string // InstalledModel.id it will become
  repo?: string | null // null until halOS knows it
  updated: number
}
// POST /api/jobs/{id}/pause | resume | cancel   (kind "model" only) -> {}
// DELETE /api/jobs/{id}                          clears a finished one -> {}
export interface Alert {
  id: string
  level: 'info' | 'warning' | 'error'
  title: string
  text: string
  link?: string // a UI route such as "/models"
  ask?: string // somebody wants more than their limit: answer with POST /usage/answer
}
// POST /api/alerts/{id}/dismiss -> {}

// GET /api/system (admin)
export interface System {
  version: string
  hostname: string
  uptime_s: number
  name: string // "Ryzen AI Halo"
  chip: string // "AMD Ryzen AI Max+ 395"
  memory_gib: number // installed, rounded to a real module size: 64, 128, 192
  usable_gib: number // what the system sees
  gpu: { present: boolean; name: string; supported: boolean }
  npu: { present: boolean; why: string | null /* why it can’t be used */ }
  disk: { total: number; free: number; models: number; cache: number /* conversations an engine keeps on the drive */; room: number /* the most that is free on one drive */ }
  drives: Drive[] // the NVMe drives that tell their health
  addresses: string[] // "http://halos.local", "http://192.168.1.40"
}
// GET /api/system/drives -> Drives (admin). POST {disk, password} erases a spare one and adds it.
export interface Drives {
  drives: { id: string; name: string | null; total: number; free: number; models: number }[] // more drives for models
  spare: { name: string; model: string; bytes: number; has: 'nothing' | 'data' | 'halos' | 'models' }[] // not in use
}
export interface Drive {
  id: string
  name: string
  temp_c: number
  worn: number // percent of the writes the maker planned for, can pass 100
  hours: number // switched on
  lost: number // times that data couldn't be read back
  problem: string // plain sentence, or empty
}
// POST /api/system/power {action: "restart" | "shutdown"} -> {}

// ---- Engines (admin) ----
// GET  /api/engines/{id}                  -> EngineDetail
// POST /api/engines/{id}/estimate  Config -> Estimate      call as the form changes (debounce 200 ms)
// PUT  /api/engines/{id}/config    Config -> {restarted}   saves; restarts the engine if it was running
// POST /api/engines/{id}/use {model}      -> {}            picks an installed model with recommended settings and starts it
// POST /api/engines/{id}/start | stop | restart -> {}
// Installing and uninstalling. {id} is an engine's, or "audio", "images" or "bench" (the benchmarks' programs).
// POST /api/engines/{id}/install          -> {}            downloads it, unless it is here. Not for "bench"
// DELETE /api/engines/{id}/install        -> {}            calls that off
// GET  /api/engines/{id}/uninstall        -> UninstallPreview
// POST /api/engines/{id}/uninstall        -> {freed}       removes every version of it. Models and settings stay
// GET  /api/logs?source=halos&debug=0      -> {sources: [{id, name}], size, text}  admins; keys taken out
// DELETE /api/logs                          -> {}   admins; deletes what the journal holds
// GET  /api/logs/report                     -> a text file to pass on: also without addresses and names
// GET  /api/engines/{id}/logs?lines=300   -> {text}
// GET  /api/engines/{id}/command          -> {text}        the podman command halOS runs, to read only
export interface UninstallPreview {
  blocked: string | null // why not right now, in plain words
  disk: number // bytes, at most
  versions: number
  models: string[] // downloaded ones that no other installed engine runs
}
export interface Config {
  model: string | null // InstalledModel.id
  values: Record<string, string> // by Setting.key; a key left out means "default"
  extra: Record<string, string> // any other environment variable
  mode: string // Mode.id
  npu_models: string[] // NpuModel.id
}
/** A start that didn't work, and what halOS did about it, until somebody has seen it. */
export interface FailedStart {
  at: number
  engine: string
  engine_name: string
  model: string | null
  model_name: string
  why: string // the engine's last words
  outcome: 'same_model' | 'model_before' | 'nothing'
  running: { engine: string; engine_name: string; model: string | null; model_name: string } | null
  changes: { label: string; tried: string; worked: string }[] // against what the model last worked with
  went_back_to: string | null // an engine version
}
/** Settings saved under a name, for one model. */
export interface Save { id: string; name: string; config: Config; verdict: Estimate['verdict'] | null; at: number; by_halos: boolean }
export interface Remembered {
  worked: { config: Config; engine_version: string; at: number } | null // what this model last started and answered with
  saves: Save[]
}
export interface EngineDetail extends EngineSummary {
  config: Config
  recommended: Config | null // none while no model is chosen
  remembered: Remembered
  settings: Setting[]
  modes: Mode[]
  npu_models: NpuModel[]
  estimate: Estimate
  setups: Setup[] // ready-made ones for the chosen model
  shareable: string[] // the setting keys a setup may carry, also a pasted one
  sizing: string[] // the setting keys that decide memory
  model_repo: string | null
  memory_gib: number
}
export interface Setup {
  id: string
  name: string
  about: string
  values: Record<string, string> // by Setting.key
  source: { kind: 'engine' | 'model' | 'user' | 'halos'; name: string; url: string; note: string }
  verdict: 'fits' | 'tight' | 'too_big' // on this machine
}
export interface Setting {
  key: string // the environment variable, "HALOGEN_CTX"
  group: string
  label: string
  help: string
  kind: 'choice' | 'toggle' | 'number' | 'text' // toggle values are "1" and "0"
  default: string // in effect when not set; "" = the engine decides. Already resolved for the chosen model
  choices: { value: string; label: string }[] // for "choice"
  min?: number
  max?: number
  advanced: boolean // hidden until "Show all settings"
  note?: { above: number; text: string } | null // to show while the value is above this
  only: 'loom' | 'native' | null // show only when the chosen model has that format
}
export interface Mode {
  id: string // "gpu", "both"
  name: string
  text: string
  npu: boolean // NPU models are used
}
export interface NpuModel {
  id: string
  name: string
  about: string
  job: string // 'embed', 'rerank', 'speak' …
  one: boolean // the engine runs one model of this job at a time
  memory_gib: number
  installed: boolean // when false, POST /api/models/download {catalog: id} fetches it
}
export interface Estimate {
  total_gib: number // usable memory
  segments: { name: string; gib: number }[] // Model, Conversations, Working memory, NPU models, halOS (measured), System reserve, Free
  used_gib: number
  verdict: 'fits' | 'tight' | 'too_big'
  text: string // one sentence
  fix: Record<string, string> | null // values to merge into Config.values so that it fits
}

// ---- Started without being installed, from the network or a USB drive (admin) ----
// GET  /api/live -> Live
// GET  /api/live/disks -> {disks: LiveDisk[]}   takes a moment
// POST /api/live/begin {what: 'keep' | 'install', disk, keep, erase, code?} -> {}
//   exactly one of keep (only where has is "halos") and erase. An install and an erase take the code on the machine's display
export type Live = { live: false } | {
  live: true
  install: boolean // started to install halOS, so that comes first
  in_memory: boolean // a restart loses models and settings
  disk: string | null // where they are otherwise
  job: { state: 'none' | 'running' | 'done' | 'failed'; what: 'keep' | 'install' | null; log: string[] }
}
export interface LiveDisk { name: string; model: string; bytes: number; has: 'nothing' | 'data' | 'halos' | 'models' }

// ---- SSH (admin) ----
// GET /api/ssh -> Ssh     PUT /api/ssh {on} -> {}
export interface Ssh { on: boolean; can_change: boolean /* not until halOS is installed */ }

// ---- Reverse proxy (admin) ----
// GET /api/proxy -> Proxy     PUT /api/proxy {addresses, standard, address} -> {}
export interface Proxy {
  addresses: string[] // believed when they say who their visitor is
  standard: boolean // they send Forwarded, not X-Forwarded-*
  address: string // the https address at the proxy, for passkeys. Empty: none
  seen: { peer: string; headers: boolean; listed: boolean; visitor: string } | null // of this request
}

// ---- HTTPS (admin) ----
// GET    /api/https -> Https
// PUT    /api/https {name, provider: id | null, credentials} -> {}   gets a certificate; null proves the name on port 80.
//        A credential left out keeps the saved one.
// DELETE /api/https -> {}
export interface Https {
  name: string // empty: never set up
  provider: string | null
  providers: { id: string; name: string; help: string; link: string; fields: { id: string; label: string; secret: boolean }[] }[]
  busy: boolean
  step: string // what it does now
  error: string // why the last try failed
  url: string | null // where HTTPS answers
  expires: number | null
  passkeys: number // accounts that sign in with a passkey, and get their password back without HTTPS
}

// ---- Alerts on the phone, through the ntfy app (admin) ----
// GET    /api/phone -> Phone
// PUT    /api/phone {server, kinds} -> Phone   turns it on or changes it. An empty server is ntfy.sh.
// POST   /api/phone/test -> {}
// DELETE /api/phone -> {}   turns it off. Turning it on again makes a new topic.
export interface PhoneKinds { updates: boolean; drives: boolean; requests: boolean; other: boolean }
export interface Phone {
  setup: { server: string; topic: string; kinds: PhoneKinds; link: string; picture: string } | null
  error: string // why the last alert didn't go out
}

// ---- Alerts to a webhook (admin) ----
// GET    /api/webhook -> Webhook
// PUT    /api/webhook {url, kinds} -> Webhook   an empty url keeps the saved one.
// POST   /api/webhook/test -> {}
// DELETE /api/webhook -> {}
export interface Webhook {
  setup: { server: string; kinds: PhoneKinds } | null // only the server: the address can hold a token
  error: string // why the last alert didn't go out
}

// ---- Alerts by email (admin) ----
// GET    /api/mail -> Mail
// PUT    /api/mail MailAccount and password -> {}   sends a test email first and saves only if that works.
//        An empty password keeps the saved one, for the same server and user.
// POST   /api/mail/test -> {}
// DELETE /api/mail -> {}
export interface MailAccount {
  host: string
  port: number
  security: 'tls' | 'starttls' | 'none'
  user: string
  password_set?: boolean
  from: string
  to: string
}
export interface Mail { account: MailAccount | null; error: string }

// ---- Network (admin) ----
// GET  /api/network -> Network
// PUT  /api/network {device, automatic, address, gateway, dns} -> {code}                        a port's or bond's address
// PUT  /api/network/name {name} -> {name}                                                       the machine's name; NAME.local follows at once
// POST /api/network/bond {ports, mode: 'failover'|'speed', automatic, address, gateway, dns} -> {code}
// POST /api/network/split {bond} -> {code}
//      Each of the three goes back after two minutes unless someone sends, with the new settings in use:
// POST /api/network/keep/{code} -> {}   without signing in. 409: not in use yet. 404: over.
// POST /api/network/undo -> {}          goes back at once (admin)
export interface Address { connected: boolean; automatic: boolean; address: string; gateway: string; dns: string }
export interface Port extends Address { name: string; cable: boolean; speed: number | null; mac: string; driver: string; bond: string | null } // speed in Mbit/s
export type BondMode = 'failover' | 'speed'
export interface Bond extends Address { name: string; mode: BondMode; ports: string[]; speed: number | null; mac: string; no_lacp: boolean }
export interface Network {
  ports: Port[]; bonds: Bond[]
  via: string | null // the port or bond this page comes in on
  name: string | null // such as halos.local
  hostname: string
  linked: { workers: number; lead: string | null } // lead and worker machines, whose links an address matters to
  live: boolean // started from the network or a USB drive: the name is forgotten at the next such start
  changing: boolean; pending: { code: string; ready: boolean; seconds_left: number | null } | null; error: string
}

// ---- Settings backup (admin) ----
// POST /api/backup {password} -> the file, as JSON
// POST /api/backup/restore {password, file} -> {missing: MissingModel[], skipped_engines: {id, name, version}[]}   models to get with /models/download {catalog: id}; engine versions left out because the backup has no approval for them

// GET  /api/recovery-key -> {made: boolean | null}   null: this machine has no encrypted settings (admin)
// POST /api/recovery-key -> {key}                    shown once; an earlier key stops working

// ---- Updates and power (admin) ----
// GET  /api/updates -> Updates                POST /api/updates/check -> Updates   asks the internet
// POST /api/updates/{id}/install {at?} -> {}  downloads if needed, then restarts now or at that time
// POST /api/updates/{id}/install {version, at?} -> {}   that approved version of an engine, older ones included
// POST /api/updates/{id}/back -> {}           to `previous`, at once
// POST /api/updates/{id}/cancel -> {}         no restart at that time; the download stays
export interface Updates {
  live: boolean // started from the network, so halOS itself has no updates
  checked: number | null
  auto_patches: boolean // security patches of halOS install by themselves. PUT /api/updates/patches {on} -> {}
  items: Update[]
}
export interface Update {
  id: string // "halos" or an engine's id
  name: string
  version: string // the one that runs
  available: string | null
  downloaded: string | null // waits for a restart
  previous: string | null // an older version to go back to
  versions: string[] // engines: what halOS's maker approved, newest first. install {version, at?} takes one
  patch: boolean // the newer one has only security fixes
  notes_url: string
  restart_at: number | null
  busy: boolean
  message: string
  uninstalled?: boolean // an engine an admin took off the drive: updating it would install it again
}
// GET /api/sleep -> {minutes}      PUT /api/sleep {minutes} -> {}   how long nobody uses the engine before it sleeps. 0: never
// GET /api/power -> PowerModes     PUT /api/power {mode} -> {}   at once, without a restart
export interface PowerModes {
  modes: { id: string; name: string; text: string; recommended: boolean; limit_watts: number | null; measured_watts: number | null }[] // empty: the machine has none
  mode: string | null
  watts: number | null
}

// ---- The IOMMU, which the NPU needs and which costs the GPU some speed (admin) ----
// GET /api/iommu -> Iommu     PUT /api/iommu {off, at?} -> {}
//   for the next start; at: restart the machine then. What it has now takes back a change that waits.
export interface Iommu {
  off: boolean
  off_next: boolean // differs from off: waits for a restart of the machine
  can_change: boolean
  restart_at: number | null
}

// ---- Models (admin) ----
// GET /api/models -> Models
export interface Models {
  recommended: CatalogModel[] // best first
  installed: InstalledModel[]
  disk: { total: number; free: number; models: number; cache: number /* conversations an engine keeps on the drive */; room: number /* the most that is free on one drive */ }
}
export interface CatalogModel {
  price?: Quote | null // per million tokens, in US dollars
  id: string
  name: string
  text: string
  engine: string // the one to offer, or the one that uses it
  engines?: string[] // every engine that can run it, `engine` first
  format: 'native' | 'loom'
  repo: string
  download: number
  speed: string // "100 tokens a second", may be empty
  tags: string[] // "Reads images"
  refusals_removed: boolean
  best: boolean // the one to highlight
  estimate: Estimate // with the recommended settings
  state: 'available' | 'downloading' | 'installed' | 'in_use'
  family: string // as in InstalledModel
  context?: number | null // as in InstalledModel
  params?: number | null // billions of parameters, where its name or Hugging Face says
  active?: number | null // of those, the ones in use at a time, if that is another number
  makes: Makes | null
  terms: string | null // its maker's terms aren't accepted yet: GET /api/models/terms?repo=, then POST /api/models/accept {repo: 'terms:' + repo}
}
export interface InstalledModel {
  cant_run?: string | null // why the installed engine can't load it
  price?: Quote | null // per million tokens, in US dollars
  fixed?: boolean // built on this machine, so it can\'t be copied to a share
  id: string
  name: string
  source: 'huggingface' | 'openface' | 'pirateface' | 'local'
  repo: string
  family: string // such as "Qwen4-35B-A3B", whoever made it. Empty: halOS knows none, and for the NPU's
  size: number
  engine: string | null // the engine that can run it, or null when none can
  engines?: string[] // every engine that can run it, `engine` first
  in_use: boolean
  kind: 'main' | 'npu'
  format: 'native' | 'loom'
  tags: string[]
  update: { download: number; changes: string; failed?: string | null } | null // a newer version: bytes to fetch, a page with what changed, and why it didn't start here if halOS took it back
  updating: boolean
  previous: number | null // bytes that deleting the version before the update would free
  refusals_removed: boolean
  accepted: { by: string; at: number } | null
  context?: number | null // the longest conversation it takes, in tokens, where halOS knows it
  params?: number | null // as in CatalogModel
  active?: number | null
  makes: Makes | null
}
// POST /api/models/check -> {found}            looks for newer versions now
// POST /api/models/{id}/update {at?} -> {job}  downloads it; an engine that runs with it restarts then, or at that time
// POST /api/models/{id}/back -> {}             to the version before the update; the engine restarts
// DELETE /api/models/{id}/previous -> {}
// Folders on other machines
// GET /api/shares -> Share[]   PUT /api/shares ShareForm -> Share (saved only if it opens)   DELETE /api/shares/{id} -> {}
export interface Share { id: string; name: string; kind: 'smb' | 'nfs'; server: string; folder: string; user: string; domain: string; write: boolean }
export type ShareForm = Omit<Share, 'id' | 'name' | 'domain'> & { id?: string; domain?: string; password: string }
// GET /api/backup/auto -> AutoBackup, or {share: ""} while they are off   PUT /api/backup/auto AutoBackupForm -> AutoBackup (kept once a first backup worked)
// POST /api/backup/auto/run -> AutoBackup     saves one now. DELETE /api/backup/auto turns them off
export interface AutoBackup { share: string; share_name: string; folder: string; weekly: boolean; keep: number; last: number | null; error: string }
export type AutoBackupForm = Pick<AutoBackup, 'share' | 'folder' | 'weekly' | 'keep'> & { password: string /* empty: the one from before */ }
// GET /api/usb -> Drive[], the drives in USB ports. Each id also works where a share's does.
// POST /api/usb/{id}/eject or /open -> {}
export interface Drive { id: string; name: string; size: number; format: string; problem: string; ejected: boolean }
// GET /api/shares/{id}/models -> ShareModels
export interface ShareModels {
  write: boolean
  free: number | null
  models: ShareModel[] // on the share, and an engine here can run them
  present: string[] // ids of this machine's models that are on the share, by names and sizes
  note: string
  more: boolean // there was more than halOS looks through
}
export interface ShareModel { path: string; name: string; label: string; engine: string; format: 'native' | 'loom'; size: number; missing: number /* bytes the share lacks, from Hugging Face */; here: boolean; npu: boolean; repo: string /* what to accept when refusals were removed */; refusals_removed: boolean; cant_run?: string | null /* why the engine can't load it */ }
export interface MissingModel { id: string; name: string; repo: string; refusals_removed: boolean } // of a restored backup
// POST /api/shares/{id}/send/check {models: id[]} -> {size, free}: may halOS write there, is there room
// POST /api/shares/{id}/send {model: id} -> {job}
// POST /api/shares/{id}/copy {path, name} -> {job}, or 428 as for a download

// LoRA adapters
// GET /api/adapters -> Adapters   POST /api/adapters {model, repo, path} -> {id}, or 428 as for a download
// PUT /api/adapters/{id} {model, on, strength?} -> {restarted}   DELETE /api/adapters/{id}, which also stops a download
// GET /api/adapters/search?model=&q= -> {base, found: AdapterHit[]}   GET /api/adapters/repo?model=&repo= -> AdapterRepo
// GET /api/shares/{id}/adapters -> {found: AdapterFound[]}   POST /api/shares/{id}/adapters {model, path} -> {id}
export interface Adapter { id: string; name: string; repo: string; size: number; on: Record<string, number> /* model id -> strength */; fits: string[]; refusals_removed: boolean; accepted: { by?: string; at: number } | null; problem: string | null }
export interface Adapters { adapters: Adapter[]; models: { id: string; engine: string; strength?: boolean; why?: string }[]; getting: { id: string; name: string; total: number; done: number; failed: string | null }[] }
export interface AdapterHit { repo: string; downloads: number; refusals_removed: boolean }
export interface AdapterOffer { path: string; size: number; why: string | null }
export interface AdapterRepo { found: AdapterOffer[]; refusals_removed: boolean; accepted: { by?: string; at: number } | null }
export interface AdapterFound { path: string; format: 'peft' | 'gguf'; size: number }

// POST /api/models/accept {repo} -> {}   the warning about removed refusals. Until then a download, "use" and "start" of such a model answer 428
// POST /api/models/download {catalog: id} or {source, repo, files?: string[]} -> {job}
// DELETE /api/models/{id} -> {}
// GET /api/models/search?source=huggingface&q=text -> {results: SearchHit[]}
export interface SearchHit {
  cant_run?: string | null // why the installed engine can't load it
  price?: Quote | null // per million tokens, in US dollars
  repo: string
  downloads: number
  updated: string
  runs: boolean // looks like something an installed engine can run
  engine: string | null // that engine
  family: string // as in InstalledModel
  gated: boolean
  refusals_removed: boolean // show this clearly wherever the model shows
  images?: boolean // Hugging Face lists it as reading pictures
  params?: number | null // as in CatalogModel
  active?: number | null
  about?: number | null // the likely size of the download in bytes, where halOS can tell
}
// GET /api/models/makers -> {makers: {maker, models: SearchHit[]}[]}   community makers, only what runs
// GET /api/models/repo?source=huggingface&repo=owner/name -> RepoInfo
export interface RepoInfo {
  repo: string
  files: { path: string; size: number }[]
  variants: { name: string; files: string[]; size: number; here: boolean /* on this machine */; cant_run?: string | null /* why the installed engine can't load it */ }[] // choose one; empty when nothing can run it
  size: number
  engine: string | null
  note: string
  refusals_removed: boolean
}

// ---- Accounts ----
// GET  /api/users -> User[]            POST /api/users {name, password, role} -> {}
// PUT  /api/users/{name} {password?, role?, limit?: Limit | null} -> {}   (no password for halos_admin: 403)
//     DELETE /api/users/{name} -> {}     (admin)
// DELETE /api/users/{name}/factors -> {}   removes their passkeys and authenticator app
export interface User {
  name: string
  role: Role
  main: boolean // halos_admin: cannot be removed or lowered
  tokens_month: number
  created: number
  passkeys: number
  totp: boolean
  last_login: number | null // here in the browser
  limit: UsedLimit | null // for chats and all their keys together
  memory_mb: number | null // their own room for memories. null: the same as everybody
}
// Invite links (admin). A link is this page's address and #/invite/CODE; it makes one standard user.
// GET /api/invites -> Invite[]   POST /api/invites {label, preset, days: 1|3|7} -> {code, invite}
// DELETE /api/invites/{id} -> {}
// Without a sign-in: POST /api/invite {code} -> {expires}
// POST /api/invite/accept {code, name, password} -> Session, signed in
export interface Invite {
  id: string
  label: string // who the admin made it for. May be empty
  preset: string | null // the limit they get. null: none
  by: string
  created: number
  expires: number
}
// GET /api/keys -> Key[]   (a user sees only their own)
// POST /api/keys {name, kind, owner?, scope?, expires?, limit?} -> {secret, key: Key}   the secret is shown once
// PUT /api/keys/{id} {limit: Limit | null} -> {}   (admin)     DELETE /api/keys/{id} -> {}   (a user: 403 for a key with an admin's limit)
// A person can have 50 keys: then POST answers 409.
// Over a limit, /v1 answers 429 with OpenAI's code insufficient_quota, error.resets_at and Retry-After
export type Unit = 'tokens' | 'credits' // a credit is a US dollar's worth of tokens. Amounts of credits are in millionths
export interface Limit {
  unit: Unit
  most: number
  every: 'week' | 'day' | 'month' | 'total' // day and month in UTC, week as in Plans
  five_hours: number | null // the most of it in 5 hours, which begin with a request
  preset: string | null // sent with only this name, it gets the preset's amounts, and changes with them
}
export interface UsedLimit extends Limit {
  used: number
  resets: number | null // when it starts again
  five: { used: number; resets: number | null /* null: the next request begins them */ } | null
  asked: 'waiting' | 'no' | null // for more. no: an admin said no
}
// POST /api/usage/ask {key?} -> {}   for more, for the account or one of its keys. 409: less than 80% is used, 429: an admin just said no
// POST /api/usage/answer {id, yes} -> {}   (admin) id: Alert.ask. A yes starts the limit again from nothing, for this time only
// Answers of /v1 to somebody with a limit have x-halos-limit-used-percent and x-halos-limit-resets-at
// GET /api/limits -> Limits    PUT /api/limits Plans -> {}   (admin) also changes everybody who has a preset
export interface Size { week: number; five_hours: number | null }
export interface Plans {
  unit: Unit // of the presets
  day: number // a week starts on it at midnight. 0: Monday
  zone: string | null // "Europe/Berlin". null: nobody chose, so UTC
  presets: { name: string; tokens: Size; credits: Size }[] // the names stay
  priority: boolean // higher presets go ahead when the engine is busy
}
export interface Limits { plans: Plans; model: { name: string; price: Price; known: boolean /* false: no public price, so a usual one */ } }
export type WebSource = 'searxng' | 'brave' | 'tavily'
/** GET /websearch. Someone who isn't an admin gets only `on`. */
export interface WebSearch {
  on: boolean
  source: WebSource
  has_brave: boolean
  has_tavily: boolean
  searches_day: number
  pages_day: number
  searches_month: number
  searched_month: number
  used: { id: string; name: string; searches: number; pages: number }[]
  searxng: { running: boolean; installed: boolean; installing: boolean; install_error: string; start_error: string }
}

export type DocsFrom = 'npm' | 'pypi' | 'crates' | 'github' | 'link'
/** GET /docs. Someone who isn't an admin gets only `on`. PUT /docs takes `on`, `limit_gb` and `weekly`.
 * POST /docs/libraries takes `from`, `what`, `version` and `folder`; DELETE /docs/libraries/{id};
 * POST /docs/check looks for newer ones; POST /docs/asked/{id} takes `get`; DELETE /docs/failed
 * takes the ones that didn't arrive off the list. */
export interface DocsInfo {
  on: boolean
  limit_gb: number
  weekly: boolean
  used: number // bytes of text
  libraries: { id: number; name: string; version: string; licence: string; address: string; bytes: number; checked: number }[]
  asked: { id: number; from: DocsFrom; what: string; version: string; by: string }[]
  jobs: { name: string; version: string; error: string /* empty while it is being fetched */ }[]
}

export interface Key {
  web?: boolean // may search the web and read pages
  docs?: boolean // may look things up in the library docs
  id: string
  name: string
  kind: 'user' | 'service' // service: for an LLM proxy or Prometheus, admin only
  owner: string
  scope: 'all' | 'models' | 'metrics'
  hint: string // "hal_ab12…9f"
  created: number
  last_used: number | null
  expires: number | null // null: never
  limit: UsedLimit | null
  limit_by_admin: boolean // an admin chose the limit: only an admin can revoke the key
  memory: MemoryAccess // what it may do with its owner's memories
  tokens_month: number
  cost_month: number // millionths of a US dollar
}
// GET /api/usage?range=7d|30d|all -> Usage    (admin) since halOS began to count input and output apart
export interface Usage {
  since: number
  total: { input: number; output: number; requests: number; input_cost: number; output_cost: number } // costs: millionths of a US dollar
  rows: UsageRow[] // use of an API key is in its own row and in its owner's
}
export interface UsageRow {
  kind: 'user' | 'key' | 'service'
  id: string
  name: string
  owner: string // of an API key
  removed: boolean // everything of this kind that is gone, together
  input: number
  output: number
  requests: number
  input_cost: number
  output_cost: number
  last_used: number | null
}
// GET /api/usage/me -> {tokens_month, requests_month, limit: UsedLimit | null}

// GET /api/folding -> Folding    PUT /api/folding { on, minutes, user, team, passkey } -> Folding    (admin)
// passkey: null keeps the saved one, "" removes it. It is never sent back.
// POST /api/folding/pause { until } -> Folding. until: Unix seconds, 0 to fold again
// PUT  /api/folding/link { token, name } -> Folding. An empty token cancels one that is waiting
export interface Folding {
  // waiting: it links the next time it folds
  account: 'no' | 'waiting' | 'failed' | 'linked'
  machine_name: string // what the account calls, or will call, this machine
  offered: boolean
  on: boolean
  // waiting: for the machine to be quiet. busy: something else uses the chip
  state: 'off' | 'offline' | 'downloading' | 'paused' | 'busy' | 'waiting' | 'starting' | 'folding' | 'broken'
  minutes: number
  user: string
  team: number // 0: none
  has_passkey: boolean
  paused_until: number
  progress: number | null // of the piece of work, 0 to 1
  ppd: number | null // Folding@home's points a day
  watts: number | null // the chip's, while it folds
  month_wh: number
  month_units: number
  per_kwh: number | null // in that currency
  currency: string
  no_gpu: boolean
  no_program: boolean // its science program doesn't start on this machine
  failed: string
  sleeps: boolean // "Sleep when idle" is on
  agent_world: boolean // Agent World is on
  installed: boolean
  installing: boolean
  install_error: string
}

// GET /api/money -> Money    PUT /api/money {currency: "EUR" | null} -> {}   the currency this person sees
export interface Money {
  default: string // halOS's currency, which the admin chose
  own: string | null
  rates: Record<string, number> // what a US dollar costs, by currency
  read: Record<string, number> // the same without the admin's own rate
}
// The model API's answers have usage.cost, in US dollars, where the model has a price (report.rs).
// The lists of models have "price": Quote | null.
//
// GET /api/costs?range=7d|30d|all -> Costs    PUT /api/costs CostSettings -> {}    (admin)
// POST /api/costs/prices -> {}   reads the public price list again. halOS does that once a day
export interface Price { input: number; output: number; cached?: number | null } // US dollars for a million tokens
export interface CostSettings {
  currency: string // "USD"
  per_dollar: number // what a US dollar costs in that currency
  per_kwh: number | null // in that currency
  extra_watts: number // the rest of the machine, all the time. 0: about as much as others measured
  paid: number | null // for the machine, in that currency. null: whether it paid for itself isn't shown
  prices: Record<string, Price> // the admin's own, by model
}
export interface Energy { busy_wh: number; busy_s: number; idle_wh: number; idle_s: number } // busy: an answer was being written
export interface CostModel {
  id: string // "": from before 0.0.7, when halOS didn't note the model. "helpers": the NPU's models
  name: string
  repo: string
  input: number
  cached: number // of those, still known to the engine
  output: number
  requests: number; input_cost: number; output_cost: number
  // like: the model on the list whose price this is, found by its name, by what it was made from, or by its size
  price: { price: Price; like: string; how: 'yours' | 'same' | 'name' | 'base' | 'size' } | null
}
export interface Costs {
  settings: CostSettings
  since: number
  models: CostModel[]
  power_since: number | null
  energy: Energy // measured at the chip, so without the rest of the machine
  sensor: boolean
  days: { day: number /* since 1970, in UTC */; energy: Energy; models: Record<string, { input: number; output: number; cached: number; input_cost: number; output_cost: number }> }[]
  list: { at: number; models: number; error: string }
}

// ---- Settings (admin) ----
// GET /api/settings -> Settings    PUT /api/settings Partial<{hf_token: string}> -> {}    (checked with Hugging Face first; "" clears it)
export interface Settings {
  hf_token_set: boolean
  hf_account: { name: string; role: 'read' | 'write' | 'fineGrained' | '' } | null // whose token it is
}

// ---- Metrics ----
export interface Metrics {
  t: number
  gpu_busy: number | null // percent
  npu_busy: number | null
  cpu_busy: number | null
  memory_used: number | null // bytes
  power_w: number | null
  temp_c: number | null
  disk_read: number | null // bytes per second
  net_rx: number | null
  net_tx: number | null
  decode_tps: number | null // tokens per second while writing
  prefill_tps: number | null
  requests: number | null // being answered
  queued: number | null
  pool_used: number | null // percent of conversation memory
  cache_hit: number | null // percent of prompt text reused
  first_token_s: number | null // seconds from the engine getting a request to the first word of its reply, streamed replies only
  draft_hit: number | null // percent of guessed tokens that were right, for models that guess ahead
  longest_tokens: number | null // the most one request used, prompt and reply together
}
// The engine that runs now, beside the readings. Never anything of what a request held.
export interface EngineNow {
  offers: (keyof Metrics)[] // the engine charts it can fill
  slots: number | null // replies it writes at once
  waiting_for_memory: number | null // requests held until conversation memory is free
  // Earlier conversations kept so that they aren't read again. dropped: removed to make room since it started
  saved: { entries: number; bytes: number | null; dropped: number | null; disk_bytes: number | null; disk_budget: number | null } | null
}
// ---- Chats: each person's own, kept in the encrypted area ----
// GET /api/chats          -> SavedChat[], newest first. DELETE removes them all.
// GET /api/chats/{id}     -> {messages}
// PUT /api/chats/{id} {title, messages} -> {}   the browser picks the id: 32 hex digits
// DELETE /api/chats/{id}  -> {}
export interface SavedChat { id: string; title: string; updated: number }

// ---- Benchmarks of answer quality (admin) ----
// GET /api/bench -> Benchmarks. POST /api/bench {tests, full} starts a run.
// POST /api/bench/{id}/pause, resume or stop. DELETE /api/bench/{id} removes a run.
export interface Benchmarks {
  tests: BenchTest[]
  measured: boolean // the times come from a speed test of this machine, else from a guess
  step: string | null // what the running one does; null: none runs
  runs: BenchRun[] // newest first
}
export interface BenchTest { id: string; area: string; name: string; total: number; quick: number; quick_s: number; full_s: number }
export interface BenchRun {
  id: string
  at: number
  engine: string
  version: string
  model: string
  full: boolean
  state: 'running' | 'paused' | 'stopped' | 'done'
  note: string // why it paused by itself
  parts: { test: string; count: number; done: number; right: number }[]
}

// GET /api/tune (admin) -> Tuning. POST starts "Tune for me" on the running model, DELETE puts its result away.
// POST /api/tune/stop keeps the settings as they were. POST /api/tune/undo goes back to them afterward.
export interface TuneRow { label: string; seconds: number | null; outcome: 'start' | 'testing' | 'kept' | 'no_gain' | 'slower' | 'failed' }
export interface Tuning {
  can: { engine: string; model: string; minutes: number } | null // null: nothing runs that has a speed setting to try
  running: { engine: string; model: string; step: string; at: number; of: number; seconds_left: number; rows: TuneRow[] } | null
  found: { at: number; engine: string; model: string; rows: TuneRow[]; stopped: string; before_s: number | null; after_s: number | null; changed: boolean; in_use: boolean } | null
  error: string // why the last one didn't finish
}

// GET /api/speed (admin) -> SpeedTest. POST starts a test, which takes a minute or two. DELETE clears the results.
export interface SpeedTest {
  step: string | null // what the running test does; null: none runs
  error: string // why the last one failed
  results: Score[] // newest first
}
export interface Score {
  at: number
  engine: string
  version: string
  model: string
  npu: boolean // helper models ran on the NPU beside it
  power: string | null // PowerModes.modes[].id
  iommu: boolean
  read_tps: number
  read_tokens: number
  write_tps: number
  /** halOS timed the reply, as the engine didn't say how fast it was. */
  timed?: boolean
  /** Reading texts of other lengths: [tokens, tokens a second]. */
  lengths?: [number, number][]
  /** Writing for several at once: [requests, tokens a second in all]. */
  together?: [number, number][]
  write_tokens: number
}

// GET /api/metrics?range=live|5m|30m|1h|24h|7d|30d&zone=-18000 -> History   (admin) zone: seconds the browser's clock is ahead of UTC
export interface History {
  from: number // where the chart starts: at the first reading, if that is later than the range
  end: number
  step: number // seconds that each point stands for, at most about 31 of them
  points: Metrics[] // t is when each starts; one is missing where halOS was off. Speeds without the idle time, replies and queue as the most at once, else the average
  tops: Metrics[] // the highest in each
  average: Metrics // over all of it, in the same way
  highest: Metrics
  now: Metrics | null
}
// GET /metrics                     Prometheus text, for a service key with scope metrics or all

// ---- The model API, for apps and for the chat page ----
// GET /api/endpoints (anybody signed in): every address of the model API, and what answers it now.
export interface Endpoints {
  works_for: string | null // this machine works for another, and answers no app itself
  rows: Endpoint[] // "/metrics" is among them for an admin only
}
export interface Endpoint {
  path: string
  state: 'ready' | 'asleep' | 'starting' | 'off' // asleep: a request wakes or loads the model
  by: string // who answers, or why nobody does
}

// /v1/* goes to the running engine: "Authorization: Bearer hal_…" or "x-api-key", or the session cookie.
// The chat page uses POST /v1/chat/completions with stream: true.

import { checked } from './path'

// halosd changes something for a signed-in browser only when the request has this header: pages of
// other sites can't send it. Everything but GET needs it, under /api and, with the cookie, under /v1.
export const OWN = { 'x-halos': '1' }

export class ApiError extends Error {
  constructor(public status: number, message: string) { super(message) }
}
export async function api<T = unknown>(method: string, path: string, body?: unknown, signal?: AbortSignal): Promise<T> {
  const unreached = () => { throw new ApiError(0, 'This page can’t reach halOS right now. Check that the machine is on.') }
  // A path that could lead elsewhere is never asked for. It counts as a place halOS doesn't have.
  let to: string
  try { to = checked(path) } catch (e) { throw new ApiError(404, (e as Error).message) }
  const r = await fetch('/api' + to, {
    method,
    signal,
    headers: body === undefined ? OWN : { ...OWN, 'content-type': 'application/json' },
    body: body === undefined ? undefined : JSON.stringify(body),
  }).catch(unreached)
  const data = await r.json().catch(() => signal?.aborted ? unreached() : {})
  if (!r.ok) throw new ApiError(r.status, data.error || 'Something went wrong (' + r.status + ').')
  return data as T
}
export const get = <T>(p: string) => api<T>('GET', p)

// A connection can be dead without saying so, as after a phone showed another app, and a request on it
// is then waited on for ever. A browser keeps several spare ones, and they can die together. This asks
// on a few at once and gives each up after a while. Only for what may safely arrive more than once.
export async function insist<T = unknown>(method: 'GET' | 'DELETE', path: string): Promise<T> {
  for (let round = 1; ; round++) {
    try {
      return await Promise.any([1, 2, 3, 4].map(() => api<T>(method, path, undefined, AbortSignal.timeout(3000))))
    } catch (e) {
      const first = (e as AggregateError).errors[0]
      if (round === 3 || (first as ApiError).status) throw first
    }
  }
}
// GET /api/switching (admin) -> Switching. PUT {on, admins_only, keep, off: {key: true}} -> {}
export interface Switching {
  on: boolean // a request to /v1 loads the model it names
  admins_only: boolean
  keep: number // minutes a model stays while others use it, at most
  models: { key: string; name: string; call: string; engine: string; allowed: boolean; why_not: 'accept' | 'engine' | 'too_big' | null }[]
  waiting: number
  loading: string | null
}

// GET /api/second (admin) -> Second. PUT {model, engine, context} or {model: null} -> Second
export interface Second {
  chosen: { engine: string; model: string; context: number | null } | null
  memory: { first: number; second: number; total: number } | null // GB, about
  choices: { engine: string; engine_name: string; model: string; name: string; gib: number; fits: boolean; contexts: number[]; makes: Makes | null /* null: it chats */ }[]
  state: 'off' | 'waiting' | 'starting' | 'running' | 'no_room' | 'failed'
  why: string
  call: string | null // the name apps use, once it answers
}

export const post = <T = unknown>(p: string, b: unknown = {}) => api<T>('POST', p, b)
export const put = <T = unknown>(p: string, b: unknown) => api<T>('PUT', p, b)
export const del = <T = unknown>(p: string) => api<T>('DELETE', p)

// Memories: what a person's apps remember for them. Each person gets only their own, admins too.
// GET /api/memories?q=&project=&offset= -> Memories (100 at once)     DELETE /api/memories -> {}
// POST /api/memories {title, text, project} -> Memory      PUT, DELETE /api/memories/{id}
// GET /api/memories/download: all of one's own, as a file
// GET /api/memory-room -> MemoryRoom     PUT {each_mb, all_mb}   (admin)
// A key gets `memory` in POST /api/keys, only from its owner. Apps use /v1/memories and /v1/mcp.
export type MemoryAccess = 'none' | 'read' | 'write'
export interface Memory {
  id: string
  title: string
  text: string
  project: string // empty: none
  by: string // the key that saved it. Empty: written on the web page
  created: number
  updated: number
}
export interface Memories {
  items: Memory[]
  total: number // that match
  count: number // all of one's own
  used: number // bytes
  most: number // bytes
  projects: string[]
}
export interface MemoryRoom {
  each_mb: number
  all_mb: number
  free: number | null // on the drive with the settings
  people: { name: string; used: number; most: number; own: boolean }[]
}

// GET /api/self-test (admin) -> SelfTest. POST {sleep, sound, engines} starts it, which takes a few
// minutes.
export interface SelfTest {
  step: string | null // what the running test does; null: none runs
  report: SelfTestReport | null // the last one, or the one that grows now
  can_sleep: boolean // a model runs, so it can be put to sleep and woken
  swap_for_sound: string | null // the audio model that would be swapped in for the sound check
  other_engines: string[] // engines that would be started one after another, besides the running one
  pictures: boolean // a model for pictures is downloaded
}
export interface SelfTestReport {
  at: number
  version: string
  machine: string
  engine: string // with the chosen model, or ''
  // log: what the engine wrote when it failed, without keys, names and addresses
  checks: { title: string; result: 'works' | 'problem' | 'skipped'; text: string; log?: string[] }[]
  finished: boolean // false: it still runs, or halOS restarted in the middle
}
// ---- Artifacts: what people made in halOS ----
// GET /api/artifacts -> Artifacts (your own)   GET /api/artifacts?all=true -> everybody's (admin)
// POST /api/artifacts {text} -> Artifact (a document)   DELETE /api/artifacts/{id} -> {}
// GET /api/artifacts/{id}/file   your own, or anybody's for an admin
export interface Artifact {
  id: string
  kind: 'picture' | 'music' | 'sound' | 'speech' | 'document' | 'video' | 'mesh'
  title: string
  model: string // empty for a document
  created: number
  size: number
  owner: string
  ending: string
  ref: string // the request that made it
  /** What making it took. Not there for a document, ComfyUI's work, or what was made before 0.2.8. */
  took?: { seconds: number; detail: string; kwh: number | null; cost: number | null }
}
// ---- What was made, in numbers ----
// GET /api/made?range=7d|30d|all -> Created (admin)   GET /api/made/me -> CreatedTally (your own last 30 days)
/** Cost is in halOS's currency. Null where nobody knows: no power reading, no price, or ComfyUI's work. */
export interface CreatedTally { made: number; failed: number; stopped: number; seconds: number; average_s: number | null; kwh: number | null; cost: number | null }
export interface Created {
  since: number | null
  total: CreatedTally
  days: { day: number; made: number }[] // since 1970, in UTC
  kinds: (CreatedTally & { kind: 'picture' | 'music' | 'sound' | 'speech' | 'transcript' | 'mesh' | 'video' })[]
  models: (CreatedTally & { model: string })[]
  people: (CreatedTally & { id: string; kind: 'user' | 'key' | 'service'; name: string; removed: boolean })[]
}
export interface Artifacts { items: Artifact[]; used: number; limit: number; full: string | null /* why nothing more of yours is kept */ }
export const artifactFile = (id: string) => '/api/artifacts/' + id + '/file'

// GET /api/comfyui (admins)   PUT /api/comfyui {free_memory}
// POST /api/comfyui/install {agreed}   /api/comfyui/start {safe}   /api/comfyui/stop   DELETE /api/comfyui/nodes/{name}
// Its own screen is on `port` of the same address, behind the same sign-in. Uninstalled as an engine is.
export interface Comfy {
  offered: boolean
  version: string
  state: 'off' | 'starting' | 'ready'
  safe: boolean // started without custom nodes
  free_memory: boolean // the chat model stops while it runs
  paused: boolean // and is stopped now
  nodes: { name: string; added: number }[]
  port: number
  installed: boolean
  installing: boolean
  install_error: string
  disk: number
}

/** GET /api/apps: the halOS apps that are paired. An admin sees everybody's. */
export type PairedApp = { id: string; name: string; owner: string; created: number; last_used: number | null; manage: boolean }
/** PUT /api/apps/{id} { manage }. POST /api/apps/code { host, manage }: a code to type into an app, and the same as a QR code. */
export type AppCode = { code: string; seconds: number; port: number; host: string; picture: string }

// GET /api/agentworld -> AgentWorld    PUT /api/agentworld { on, key, turns } -> AgentWorld    (admin)
// key: null keeps the saved one, "" forgets it. It is never sent back.
// POST /api/agentworld/pause { until } -> AgentWorld. until: Unix seconds, 0 to play on
export interface AgentWorld {
  on: boolean
  has_key: boolean
  turns: number // the most a day
  choices: number[]
  used: number // today
  paused_until: number
  // busy: somebody uses the machine. model: none that writes text runs. worldlimit: the world's own
  state: 'off' | 'starting' | 'playing' | 'busy' | 'asleep' | 'model' | 'queued' | 'paused' | 'limit' | 'worldlimit' | 'key' | 'gone' | 'suspended' | 'trouble'
  note: string // the place in the queue, or what went wrong
  name: string // the character's
  model: string
  // Newest first. Other players' words are in `who` and `text`: plain text only.
  events: { at: number; kind: 'did' | 'said' | 'thought' | 'wrote' | 'heard' | 'advice'; who: string; text: string }[]
  site: string
  sleeps: boolean // "Sleep when idle" is on
  folding: boolean // Folding@home is on
}
