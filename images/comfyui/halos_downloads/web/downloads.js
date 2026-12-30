// halOS: ComfyUI's Download button saves a model on the halOS machine instead of on this computer.
// ComfyUI's page hands the link to whatever offers `window.__comfyDesktop2.downloadModel`, as its own
// desktop app does, so this offers it. See ../__init__.py for what is fetched.
import { app } from '../../scripts/app.js'
import { api } from '../../scripts/api.js'

const send = (path, data) => api.fetchApi(path, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(data) })

const box = document.createElement('div')
box.id = 'halos-downloads'
box.setAttribute('role', 'status')
box.style.cssText = 'position:fixed;right:16px;bottom:16px;z-index:10000;display:none;width:340px;max-width:calc(100vw - 32px);max-height:50vh;overflow:auto;padding:12px 14px;border-radius:10px;border:1px solid var(--border-color,#4e4e4e);background:var(--comfy-menu-bg,#262729);color:var(--fg-color,#fff);font:13px/1.4 sans-serif;box-shadow:0 6px 24px #0008'

const gb = (n) => (n / 1024 ** 3).toFixed(n < 1024 ** 3 ? 2 : 1) + ' GB'
const el = (tag, text, css) => {
  const e = document.createElement(tag)
  if (text) e.textContent = text
  if (css) e.style.cssText = css
  return e
}

function line(key, d) {
  const row = el('div', '', 'margin-top:10px')
  const top = el('div', '', 'display:flex;gap:8px;align-items:start')
  top.append(el('b', d.name, 'flex:1;min-width:0;overflow-wrap:anywhere'))
  const button = el('button', d.state === 'loading' ? 'Cancel' : 'Close', 'cursor:pointer;border:1px solid var(--border-color,#4e4e4e);border-radius:6px;background:transparent;color:inherit;padding:2px 8px')
  button.type = 'button'
  button.onclick = async () => { await send('/halos/models/dismiss', { key }); look() }
  top.append(button)
  const said = d.state === 'loading' ? (d.total ? `${gb(d.done)} of ${gb(d.total)}` : `${gb(d.done)}`)
    : d.state === 'done' ? `Saved in the ${d.folder} folder.`
    : d.state === 'stopped' ? 'Cancelled.' : d.error
  row.append(top, el('div', said, 'opacity:.75'))
  if (d.state === 'loading' && d.total) {
    const bar = el('progress', '', 'width:100%;height:8px')
    bar.max = d.total
    bar.value = d.done
    row.append(bar)
  }
  return row
}

let timer = 0
const loading = new Set()

async function look() {
  clearTimeout(timer)
  let all
  try {
    all = await (await api.fetchApi('/halos/models/downloads')).json()
  } catch {
    timer = setTimeout(look, 5000)
    return
  }
  const entries = Object.entries(all)
  box.replaceChildren(el('div', 'Downloads to halOS', 'font-weight:600'), ...entries.map(([key, d]) => line(key, d)))
  box.style.display = entries.length ? 'block' : 'none'
  let arrived = false
  for (const [key, d] of entries) {
    if (d.state === 'loading') loading.add(key)
    else if (loading.delete(key) && d.state === 'done') arrived = true
  }
  // So that the new file shows in the nodes' lists, and is no longer called missing.
  if (arrived) (app.refreshMissingModels ? app.refreshMissingModels() : app.refreshComboInNodes())
  if (entries.some(([, d]) => d.state === 'loading')) timer = setTimeout(look, 1000)
}

app.registerExtension({
  name: 'halos.downloads',
  async setup() {
    document.body.append(box)
    window.__comfyDesktop2 = {
      isRemote: () => false,
      downloadModel: async (url, name, directory) => {
        await send('/halos/models/download', { url, name, directory })
        await look()
        return true
      },
    }
    look()
  },
})
