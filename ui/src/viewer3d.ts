// Shows a .glb file that can be turned and zoomed. Loaded only when there is one to show: the
// library is large.
import { Box3, DirectionalLight, LoadingManager, PerspectiveCamera, PMREMGenerator, Scene, Texture, Vector3, WebGLRenderer, type Mesh } from 'three'
import { OrbitControls } from 'three/examples/jsm/controls/OrbitControls.js'
import { RoomEnvironment } from 'three/examples/jsm/environments/RoomEnvironment.js'
import { GLTFLoader } from 'three/examples/jsm/loaders/GLTFLoader.js'

/** Draws the file into `box`. The answer takes it away again. */
export async function show(box: HTMLElement, data: ArrayBuffer) {
  // A .glb carries its textures inside itself. One that names a file elsewhere gets nothing.
  const manager = new LoadingManager()
  manager.setURLModifier((url) => url.startsWith('blob:') ? url : 'data:,')
  const model = (await new GLTFLoader(manager).parseAsync(data, '')).scene

  const renderer = new WebGLRenderer({ antialias: true, alpha: true })
  renderer.setPixelRatio(Math.min(devicePixelRatio, 2))
  const scene = new Scene()
  const around = new PMREMGenerator(renderer)
  const room = around.fromScene(new RoomEnvironment(), 0.04)
  scene.environment = room.texture
  const sun = new DirectionalLight(0xffffff, 1)
  sun.position.set(2, 4, 3)
  scene.add(sun, model)

  // Far enough back that all of it shows, whatever its size.
  const bounds = new Box3().setFromObject(model)
  const middle = bounds.getCenter(new Vector3())
  const radius = bounds.getSize(new Vector3()).length() / 2 || 1
  const camera = new PerspectiveCamera(35, 1, radius / 100, radius * 100)
  const away = radius / Math.sin((35 * Math.PI) / 360)
  camera.position.set(away * 0.55, away * 0.35, away * 0.76).add(middle)

  const controls = new OrbitControls(camera, renderer.domElement)
  controls.target.copy(middle)
  const draw = () => renderer.render(scene, camera)
  controls.addEventListener('change', draw)
  controls.update()
  const fit = () => {
    const { clientWidth: w, clientHeight: h } = box
    if (!w || !h) return
    renderer.setSize(w, h, false)
    camera.aspect = w / h
    // A narrow box shows as much to the sides as a wide one shows up and down.
    camera.zoom = Math.min(1, camera.aspect)
    camera.updateProjectionMatrix()
    draw()
  }
  const watch = new ResizeObserver(fit)
  box.append(renderer.domElement)
  watch.observe(box)
  fit()
  return () => {
    watch.disconnect()
    controls.dispose()
    model.traverse((o) => {
      const { geometry, material } = o as Mesh
      geometry?.dispose()
      for (const m of [material ?? []].flat()) {
        Object.values(m).forEach((v) => { if (v instanceof Texture) v.dispose() })
        m.dispose()
      }
    })
    room.dispose()
    around.dispose()
    renderer.dispose()
    renderer.forceContextLoss()
    renderer.domElement.remove()
  }
}
