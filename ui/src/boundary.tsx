// What shows when the page, or with `fallback` a part of it, fails: in place of an empty window.
import { Component, type ComponentChildren } from 'preact'

export class Boundary extends Component<{ children: ComponentChildren; fallback?: ComponentChildren }, { failed: boolean }> {
  state = { failed: false }
  static getDerivedStateFromError() { return { failed: true } }
  componentDidCatch(e: unknown) { console.error(e) }
  render() {
    if (!this.state.failed) return this.props.children
    if (this.props.fallback !== undefined) return this.props.fallback
    // Without what follows the #: an address that the page can't read would fail again.
    const again = () => location.replace(location.pathname)
    return (
      <main class="gate"><section class="pn c">
        <div class="brand">halOS</div>
        <h1>This page stopped working</h1>
        <p class="mut" role="alert">halOS itself goes on, and so do downloads and the model. Open the page again to continue.</p>
        <div class="r"><button type="button" class="b p" onClick={again}>Open halOS again</button></div>
      </section></main>
    )
  }
}
