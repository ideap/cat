<script setup lang="ts">
import { computed, ref } from 'vue'
import { apiGet, errorText, query } from '../api'
import ScopeBar from '../components/ScopeBar.vue'
import Chart from '../components/Chart.vue'
import { bucketLabel, type Row, type Trend } from '../scope'

const items = ref<Row[] | null>(null)
const trend = ref<Trend>({ buckets: [] })
const error = ref('')
const ip = ref('')
const params = ref<Record<string, string>>({})
const display = ref<Record<string, Row>>({})
const only = ref('')

async function loadLine() {
  trend.value = { buckets: [] }
  if (!ip.value) {
    return
  }
  try {
    trend.value = await apiGet<Trend>(query('/api/trend', { ...params.value, report: 'heartbeat', type: ip.value }))
  } catch (e) {
    error.value = errorText(e)
  }
}

async function load(p: Record<string, string>) {
  error.value = ''
  params.value = p
  if (!p.domain) {
    items.value = []
    return
  }
  try {
    const [report, ops] = await Promise.all([apiGet<{ items: Row[] }>(query('/api/reports/heartbeat', p)), apiGet<Row>('/api/ops').catch(() => ({ heartbeatDisplay: [] }) as Row)])
    items.value = report.items
    display.value = Object.fromEntries(ops.heartbeatDisplay.map((d: Row) => [d.metric, d]))
    if (!items.value.some(i => i.ip === ip.value)) {
      ip.value = items.value[0]?.ip || ''
    }
    await loadLine()
  } catch (e) {
    error.value = errorText(e)
  }
}

const current = computed(() => items.value?.find(i => i.ip === ip.value))
const labels = computed(() => trend.value.buckets.map(bucketLabel))
const groups = computed(() => {
  const out = new Map<string, { name: string; values: (number | null)[] }[]>()
  const ordered = [...(trend.value.series || [])].sort((a, b) => (display.value[a.name!]?.order ?? 0) - (display.value[b.name!]?.order ?? 0))
  for (const s of ordered) {
    const rule = display.value[s.name!]
    if (rule?.hidden) continue
    const parts = (s.name || '').split('.')
    const take = parts.length > 2 && ['jvm', 'cat', 'system'].includes(parts[0]) ? 2 : 1
    const group = parts.slice(0, take).join('.')
    const list = out.get(group) || []
    let values = trend.value.buckets.map(b => (s.points?.[b] ? s.points[b][2] / (rule?.scale || 1) : null))
    if (rule?.delta && !params.value.reportType) {
      let last: number | null = null
      values = values.map(v => {
        if (v === null) return null
        const step = last === null ? null : v >= last ? v - last : v
        last = v
        return step
      })
    }
    list.push({ name: (rule?.title || parts.slice(take).join('.') || group) + (rule?.unit ? `(${rule.unit})` : ''), values })
    out.set(group, list)
  }
  return [...out.entries()]
})
</script>

<template>
  <section class="card">
    <div class="page-head">
      <div>
        <h2>Heartbeat</h2>
        <p class="muted">机器与进程状态。历史模式显示每个时段的平均值</p>
      </div>
    </div>
    <ScopeBar @load="load" @error="e => (error = e)">
      <label v-if="items?.length" class="field">机器
        <select v-model="ip" @change="loadLine">
          <option v-for="i in items" :key="i.ip" :value="i.ip">{{ i.ip }}</option>
        </select>
      </label>
      <label v-if="groups.length" class="field">指标分组
        <select v-model="only">
          <option value="">全部</option>
          <option v-for="[g] in groups" :key="g" :value="g">{{ g }}</option>
        </select>
      </label>
    </ScopeBar>
    <p v-if="error" class="banner error">{{ error }}</p>
    <div v-else-if="items && items.length === 0" class="empty">当前条件下没有Heartbeat数据</div>
    <template v-else-if="current">
      <p class="meta"><span class="mono">{{ current.ip }}</span><span>最近上报 {{ new Date(current.timestamp).toLocaleString() }}</span></p>
      <details class="raw" :open="groups.length === 0">
        <summary>原始心跳内容</summary>
        <pre>{{ current.data }}</pre>
      </details>
      <div v-for="[group, lines] in groups.filter(([g]) => !only || g === only || !groups.some(([x]) => x === only))" :key="group">
        <h3>{{ group }}</h3>
        <div class="charts wide">
          <Chart v-for="l in lines" :key="l.name" :title="l.name" :labels="labels" :values="l.values" gap color="#7c3aed" />
        </div>
      </div>
    </template>
  </section>
</template>
