import '@fontsource/hanken-grotesk/latin-400.css'
import '@fontsource/hanken-grotesk/latin-500.css'
import '@fontsource/hanken-grotesk/latin-600.css'
import '@fontsource/hanken-grotesk/latin-700.css'
import '@fontsource/hanken-grotesk/latin-ext-400.css'
import '@fontsource/hanken-grotesk/latin-ext-600.css'
import '@fontsource/jetbrains-mono/latin-400.css'
import './styles.css'
import './frame.css'
import { render } from 'preact'
import { App } from './app'
import { Boundary } from './boundary'
import { applyTheme } from './theme'

applyTheme()
render(<Boundary><App /></Boundary>, document.getElementById('app')!)
