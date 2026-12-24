import { createRouter, createWebHistory } from 'vue-router'
import OverviewView from './views/OverviewView.vue'
import ReportView from './views/ReportView.vue'
import LogviewView from './views/LogviewView.vue'
import ConfigView from './views/ConfigView.vue'

const router = createRouter({
  history: createWebHistory(),
  routes: [
    { path: '/', component: OverviewView },
    { path: '/transaction', component: ReportView, props: { kind: 'transaction', title: 'Transaction' } },
    { path: '/event', component: ReportView, props: { kind: 'event', title: 'Event' } },
    { path: '/problem', component: ReportView, props: { kind: 'problem', title: 'Problem' } },
    { path: '/heartbeat', component: ReportView, props: { kind: 'heartbeat', title: 'Heartbeat' } },
    { path: '/logview', component: LogviewView },
    { path: '/config', component: ConfigView }
  ]
})

export default router
