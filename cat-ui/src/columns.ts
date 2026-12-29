import type { Row } from './scope'

export interface Column {
  key: string
  label: string
  format?: 'int' | 'num' | 'pct'
  alert?: boolean
  link?: string
  href?: string
  map?: Record<string, string>
}

export const counts: Column[] = [
  { key: 'count', label: 'Count', format: 'int' },
  { key: 'failCount', label: 'Fail', format: 'int', alert: true },
  { key: 'failPercent', label: 'Fail%', format: 'pct', alert: true }
]

export const callStats: Column[] = [...counts, { key: 'avg', label: 'Avg(ms)', format: 'num' }, { key: 'max', label: 'Max(ms)', format: 'int' }]

/** 按给定字段在前端合并行。 */
export function rollup(rows: Row[], keys: string[]): Row[] {
  const out = new Map<string, Row>()
  for (const r of rows) {
    const id = JSON.stringify(keys.map(k => r[k]))
    const acc = out.get(id) || { ...Object.fromEntries(keys.map(k => [k, r[k]])), count: 0, failCount: 0, total: 0, max: 0, sampleMessageId: r.sampleMessageId }
    acc.count += r.count
    acc.failCount += r.failCount
    acc.total += r.avg * r.count
    acc.max = Math.max(acc.max, r.max || 0)
    acc.avg = acc.count ? acc.total / acc.count : 0
    acc.failPercent = acc.count ? (acc.failCount * 100) / acc.count : 0
    out.set(id, acc)
  }
  return [...out.values()].sort((a, b) => b.count - a.count)
}


export interface Field {
  key: string
  label: string
  type?: 'num' | 'opt' | 'bool' | 'list' | 'nums' | 'password'
  options?: Record<string, string>
  hint?: string
  init?: any
}

export const opts = (...values: string[]) => Object.fromEntries(values.map(v => [v, v]))
export const split = (s: string) => s.split(/[,，\s]+/).filter(Boolean)
