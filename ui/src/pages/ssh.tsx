import { put, type Ssh } from '../api'
import { say, useGet } from '../store'
import { Btn, Chip } from '../ui'

export function SshPanel() {
  const { data, reload } = useGet<Ssh>('/ssh')
  if (!data?.can_change) return null
  const flip = async () => {
    await put('/ssh', { on: !data.on })
    reload()
    say(data.on ? 'SSH is off' : 'SSH is on')
  }
  return (
    <section class="pn r">
      <div class="fill"><h2>SSH</h2><p class="mut sm lead">A command line from another computer, for people who know Linux. Sign in as halos_admin with your password. halOS doesn’t need it.</p></div>
      {data.on ? <Chip kind="ok">On</Chip> : <Chip>Off</Chip>}
      <Btn busy="Saving" run={flip}>{data.on ? 'Turn SSH off' : 'Turn SSH on'}</Btn>
    </section>
  )
}
