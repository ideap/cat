export interface Page {
  path: string
  label: string
}

export interface Group {
  label: string
  pages: Page[]
}

/** 侧栏只列原版 CAT 的报表菜单，其余页面作为组内页签。 */
export const sidebar: Group[] = [
  { label: 'Dashboard', pages: [{ path: '/', label: '异常大盘' }, { path: '/topology', label: '全站拓扑' }, { path: '/storage', label: 'Storage 大盘' }, { path: '/statistics', label: '统计排行' }] },
  { label: 'Transaction', pages: [{ path: '/transaction', label: 'Transaction' }, { path: '/matrix', label: 'Matrix' }, { path: '/cache', label: 'Cache' }] },
  { label: 'Event', pages: [{ path: '/event', label: 'Event' }] },
  { label: 'Problem', pages: [{ path: '/problem', label: 'Problem' }] },
  { label: 'Heartbeat', pages: [{ path: '/heartbeat', label: 'Heartbeat' }] },
  { label: 'Cross', pages: [{ path: '/cross', label: 'Cross' }, { path: '/dependency', label: 'Dependency' }] },
  { label: 'Business', pages: [{ path: '/business', label: 'Business' }] },
  { label: 'State', pages: [{ path: '/state', label: 'State' }, { path: '/cluster', label: '集群' }, { path: '/overload', label: '报表容量' }] }
]

export const topnav: Group[] = [
  { label: 'Logview', pages: [{ path: '/logview', label: 'Logview' }, { path: '/trace', label: '调用链' }] },
  { label: '告警', pages: [{ path: '/alert', label: '告警记录' }, { path: '/alert-rules', label: '告警规则' }] },
  { label: '配置', pages: [{ path: '/config', label: '配置' }, { path: '/policies', label: '报表与路由策略' }, { path: '/access', label: '用户与权限' }] }
]

export function groupOf(path: string): Group | undefined {
  return [...sidebar, ...topnav].find(g => g.pages.some(p => p.path === path))
}
