import { useState } from 'preact/hooks'

const read = () => { try { return localStorage.getItem('theme') } catch { return null } }
export const isDark = () => (read() ?? (matchMedia('(prefers-color-scheme: dark)').matches ? 'dark' : 'light')) === 'dark'
export const applyTheme = (dark = isDark()) => document.documentElement.classList.toggle('dark', dark)
export function useTheme(): [boolean, () => void] {
  const [dark, setDark] = useState(isDark)
  return [dark, () => {
    try { localStorage.setItem('theme', dark ? 'light' : 'dark') } catch { /* private window */ }
    applyTheme(!dark)
    setDark(!dark)
  }]
}
