// Passkeys in the browser. The server sends and takes JSON, and the browser wants bytes. Browsers have
// functions of their own for that, but not all of those that people use.
import { post, type Session } from './api'

const bytes = (s: string) => Uint8Array.from(atob(s.replace(/-/g, '+').replace(/_/g, '/')), (c) => c.charCodeAt(0))
const text = (b: ArrayBuffer | null) => b && btoa(String.fromCharCode(...new Uint8Array(b))).replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '')

type Listed = { id: string; type: 'public-key'; transports?: AuthenticatorTransport[] }
const listed = (all?: Listed[]) => all?.map((c) => ({ ...c, id: bytes(c.id) }))

export const canUsePasskeys = () => isSecureContext && 'PublicKeyCredential' in window

// Closing the browser's own window is no error worth a technical sentence.
async function asked<T>(what: Promise<T | null>): Promise<T> {
  try {
    const c = await what
    if (c) return c
  } catch (e) {
    const name = (e as DOMException).name
    if (name === 'InvalidStateError') throw new Error('This device has a passkey for your account already.')
    if (name === 'SecurityError') throw new Error('The browser allows no passkey at this address.')
    if (name !== 'NotAllowedError' && name !== 'AbortError') throw new Error('The browser couldn’t use a passkey: ' + (e as Error).message)
  }
  throw new Error('No passkey was used. Try again when you are ready.')
}

export async function createPasskey(name: string, password: string) {
  const { id, options } = await post<{ id: string; options: any }>('/me/passkeys', { password })
  const publicKey = { ...options, challenge: bytes(options.challenge), user: { ...options.user, id: bytes(options.user.id) }, excludeCredentials: listed(options.excludeCredentials) }
  const c = await asked(navigator.credentials.create({ publicKey })) as PublicKeyCredential
  const r = c.response as AuthenticatorAttestationResponse
  await post('/me/passkeys/finish', {
    id, name,
    credential: { id: c.id, rawId: text(c.rawId), type: c.type, response: { attestationObject: text(r.attestationObject), clientDataJSON: text(r.clientDataJSON), transports: r.getTransports?.() } },
  })
}

export async function signInWithPasskey() {
  const { id, options } = await post<{ id: string; options: any }>('/login/passkey')
  const publicKey = { ...options, challenge: bytes(options.challenge), allowCredentials: listed(options.allowCredentials) }
  const c = await asked(navigator.credentials.get({ publicKey })) as PublicKeyCredential
  const r = c.response as AuthenticatorAssertionResponse
  return post<Session>('/login/passkey/finish', {
    id,
    credential: { id: c.id, rawId: text(c.rawId), type: c.type, response: { authenticatorData: text(r.authenticatorData), clientDataJSON: text(r.clientDataJSON), signature: text(r.signature), userHandle: text(r.userHandle) } },
  })
}
