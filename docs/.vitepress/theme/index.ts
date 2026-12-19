import DefaultTheme from 'vitepress/theme'
import type { Theme } from 'vitepress'
import AppScreenshot from './components/AppScreenshot.vue'
import AspireDataSourcesDiagram from './components/AspireDataSourcesDiagram.vue'
import CrateDiagram from './components/CrateDiagram.vue'
import HomeShowcase from './components/HomeShowcase.vue'
import OperationLifecycleDiagram from './components/OperationLifecycleDiagram.vue'
import './custom.css'

export default {
  extends: DefaultTheme,
  enhanceApp({ app }) {
    app.component('AppScreenshot', AppScreenshot)
    app.component('AspireDataSourcesDiagram', AspireDataSourcesDiagram)
    app.component('CrateDiagram', CrateDiagram)
    app.component('HomeShowcase', HomeShowcase)
    app.component('OperationLifecycleDiagram', OperationLifecycleDiagram)
  },
} satisfies Theme
