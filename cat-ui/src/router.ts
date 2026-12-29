import { createRouter, createWebHistory } from 'vue-router'
import DashboardView from './views/DashboardView.vue'
import ReportView from './views/ReportView.vue'
import HeartbeatView from './views/HeartbeatView.vue'
import BusinessView from './views/BusinessView.vue'
import LinkView from './views/LinkView.vue'
import TopologyView from './views/TopologyView.vue'
import StatisticsView from './views/StatisticsView.vue'
import StateView from './views/StateView.vue'
import LogviewView from './views/LogviewView.vue'
import TraceView from './views/TraceView.vue'
import AlertView from './views/AlertView.vue'
import AlertRulesView from './views/AlertRulesView.vue'
import ConfigView from './views/ConfigView.vue'
import ProblemView from './views/ProblemView.vue'
import PolicyView from './views/PolicyView.vue'
import AccessView from './views/AccessView.vue'

const router = createRouter({
  history: createWebHistory(),
  routes: [
    { path: '/', component: DashboardView },
    { path: '/dashboard', redirect: to => ({ path: '/', query: to.query }) },
    { path: '/transaction', component: ReportView, props: { kind: 'transaction', title: 'Transaction' } },
    { path: '/event', component: ReportView, props: { kind: 'event', title: 'Event' } },
    { path: '/problem', component: ProblemView },
    { path: '/heartbeat', component: HeartbeatView },
    { path: '/cross', component: LinkView, props: { kind: 'cross' } },
    { path: '/dependency', component: LinkView, props: { kind: 'dependency' } },
    { path: '/matrix', component: LinkView, props: { kind: 'matrix' } },
    { path: '/storage', component: LinkView, props: { kind: 'storage' } },
    { path: '/cache', component: LinkView, props: { kind: 'cache' } },
    { path: '/topology', component: TopologyView },
    { path: '/statistics', component: StatisticsView },
    { path: '/business', component: BusinessView },
    { path: '/metric', redirect: to => ({ path: '/business', query: to.query }) },
    { path: '/state', component: StateView, props: { kind: 'state' } },
    { path: '/cluster', component: StateView, props: { kind: 'cluster' } },
    { path: '/overload', component: StateView, props: { kind: 'overload' } },
    { path: '/logview', component: LogviewView },
    { path: '/trace', component: TraceView },
    { path: '/alert', component: AlertView },
    { path: '/alert-rules', component: AlertRulesView },
    { path: '/config', component: ConfigView },
    { path: '/policies', component: PolicyView },
    { path: '/access', component: AccessView }
  ]
})

export default router
