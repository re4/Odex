// first: installs `window.odex` (the bridge to the native host) before anything uses it
import './lib/bridge'
import { createRoot } from 'react-dom/client'
import 'highlight.js/styles/github.css'
import './styles/tokens.css'
import './styles/base.css'
import './styles/app.css'
import './styles/thread.css'
import { App } from './App'
import { browserScope, useApp } from './store/app'

// Keep native browser ownership current even while the panel is closed.
const syncBrowser = () => window.odex.browser.setScope(browserScope(useApp.getState()))
syncBrowser()
useApp.subscribe((next, prev) => {
  if (next.selectedThreadId !== prev.selectedThreadId || next.ui.newThreadProjectId !== prev.ui.newThreadProjectId) syncBrowser()
})

createRoot(document.getElementById('root')!).render(<App />)
