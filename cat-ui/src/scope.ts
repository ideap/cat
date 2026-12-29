import { reactive } from 'vue'

export type Point = [number, number, number]

export interface Series {
  type?: string
  name?: string
  gauge?: boolean
  points?: Record<string, Point>
  compare?: Record<string, Point>
}

export interface Trend {
  buckets: string[]
  trend?: Series
  series?: Series[]
}

export interface Row {
  [key: string]: any
}

/** 跨页面保留所选应用和时间。`follow` 为真时始终看当前小时。 */
export const scope = reactive({ domain: '', period: '', reportType: 'hour', follow: true })

export const spans = [
  { id: 'hour', label: '小时' },
  { id: 'day', label: '天' },
  { id: 'week', label: '周' },
  { id: 'month', label: '月' },
  { id: 'custom', label: '自定义' }
]

function toDate(period: string): Date {
  return new Date(`${period.slice(0, 16)}:00Z`)
}

function toText(date: Date): string {
  return date.toISOString().slice(0, 13) + ':00'
}

export function shift(period: string, reportType: string, step: number): string {
  const date = toDate(period)
  if (Number.isNaN(date.getTime())) {
    return period
  }
  if (reportType === 'month') {
    date.setUTCDate(1)
    date.setUTCMonth(date.getUTCMonth() + step)
  } else {
    const hours = reportType === 'day' ? 24 : reportType === 'week' ? 168 : 1
    date.setUTCHours(date.getUTCHours() + hours * step)
  }
  return toText(date)
}


export function bucketLabel(bucket: string): string {
  if (!bucket.includes('T')) {
    return `${bucket.padStart(2, '0')}分`
  }
  if (scope.reportType.startsWith('custom') && customHours(scope.period, scope.reportType) <= 48) return `${bucket.slice(8, 10)}日${bucket.slice(11, 13)}时`
  return scope.reportType === 'day' ? `${bucket.slice(11, 13)}时` : bucket.slice(5, 10)
}

/** 自定义范围在 reportType 里写作 `custom_终点`，终点不含在内。 */
export const customEnd = (reportType: string) => (reportType.startsWith('custom_') ? reportType.slice(7) : '')
export const customHours = (from: string, reportType: string) => Math.round((toDate(customEnd(reportType)).getTime() - toDate(from).getTime()) / 3600000)

export const session = reactive({ enabled: false, user: null as string | null, role: null as number | null, denied: [] as string[] })
export const can = (code: string) => !session.denied.includes(code)
