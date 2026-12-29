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

async function loadLine() {
  trend.value = { buckets: [] }
  if (params.value.reportType || !ip.value) {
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
    items.value = (await apiGet<{ items: Row[] }>(query('/api/reports/heartbeat', p))).items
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
  for (const s of trend.value.series || []) {
    const parts = (s.name || '').split('.')
    const take = parts.length > 2 && ['jvm', 'cat', 'system'].includes(parts[0]) ? 2 : 1
    const group = parts.slice(0, take).join('.')
    const list = out.get(group) || []
    list.push({ name: parts.slice(take).join('.') || group, values: trend.value.buckets.map(b => s.points?.[b]?.[2] ?? null) })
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
        <p class="muted">机器与进程状态。历史模式保留每台机器最后一次心跳</p>
      </div>
    </div>
    <ScopeBar @load="load" @error="e => (error = e)">
      <label v-if="items?.length" class="field">机器
        <select v-model="ip" @change="loadLine">
          <option v-for="i in items" :key="i.ip" :value="i.ip">{{ i.ip }}</option>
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
      <div v-for="[group, lines] in groups" :key="group">
        <h3>{{ group }}</h3>
        <div class="charts wide">
          <Chart v-for="l in lines" :key="l.name" :title="l.name" :labels="labels" :values="l.values" gap color="#7c3aed" />
        </div>
      </div>
    </template>
  </section>
</template>
