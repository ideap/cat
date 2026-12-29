<script setup lang="ts">
import { computed, ref } from 'vue'
import { apiGet, errorText, fixed, query } from '../api'
import ScopeBar from '../components/ScopeBar.vue'
import Chart from '../components/Chart.vue'
import DataTable from '../components/DataTable.vue'
import type { Column } from '../columns'
import { bucketLabel, type Point, type Row, type Trend } from '../scope'

const columns: Column[] = [
  { key: 'name', label: '指标' },
  { key: 'tagText', label: '标签' },
  { key: 'kind', label: '类型', map: { count: '计数', duration: '耗时', latest: '最新值' } },
  { key: 'count', label: 'Count', format: 'int' },
  { key: 'sum', label: 'Sum', format: 'num' },
  { key: 'avg', label: 'Avg', format: 'num' }
]
const colors = ['#0f5fad', '#067647', '#7c3aed', '#b54708']
const items = ref<Row[] | null>(null)
const trend = ref<Trend>({ buckets: [] })
const error = ref('')
const keyword = ref('')
const compare = ref('')
const params = ref<Record<string, string>>({})
const board = ref('')
const boards = ref<string[]>([])
const defined = ref<{ buckets: string[]; series: Row[] }>({ buckets: [], series: [] })

async function load(p: Record<string, string>) {
  error.value = ''
  params.value = p
  if (!p.domain && !board.value) {
    items.value = []
    return
  }
  try {
    const [report, lines, own, ops] = await Promise.all([
      apiGet<{ items: Row[] }>(query('/api/reports/business', p)),
      apiGet<Trend>(query('/api/trend', { ...p, report: 'business', compare: p.reportType ? '' : compare.value })),
      apiGet<typeof defined.value>(query('/api/business', { ...p, dashboard: board.value })),
      apiGet<Row>('/api/ops').catch(() => ({ dashboards: {} }) as Row)
    ])
    defined.value = own
    boards.value = Object.keys(ops.dashboards)
    items.value = report.items.map(i => ({ ...i, tagText: i.tags || '-' }))
    trend.value = lines
  } catch (e) {
    error.value = errorText(e)
  }
}

const labels = computed(() => trend.value.buckets.map(bucketLabel))
const rows = computed(() => (items.value || []).filter(i => `${i.name} ${i.tags}`.toLowerCase().includes(keyword.value.toLowerCase())))
const charts = computed(() =>
  rows.value.slice(0, 40).map(item => {
    const line = trend.value.series?.find(s => s.name === item.name && s.type === item.tags)
    const ratio = item.kind !== 'count'
    const value = (p: Point) => (ratio ? (p[0] ? p[2] / p[0] : 0) : p[0])
    const pick = (points?: Record<string, Point>) => trend.value.buckets.map(b => (points?.[b] ? value(points[b]) : null))
    const hasCompare = !!line?.compare && Object.keys(line.compare).length > 0
    return { key: `${item.name}|${item.tags}`, title: item.tags ? `${item.name} (${item.tags})` : item.name, gap: ratio, values: pick(line?.points), compare: hasCompare ? pick(line?.compare) : [] }
  })
)
</script>

<template>
  <section class="card">
    <div class="page-head">
      <div>
        <h2>Business</h2>
        <p class="muted">业务指标：计数显示次数，耗时显示平均值；虚线为对比曲线</p>
      </div>
    </div>
    <ScopeBar @load="load" @error="e => (error = e)">
      <label v-if="boards.length" class="field">看板
        <select v-model="board" @change="load(params)">
          <option value="">本应用</option>
          <option v-for="b in boards" :key="b" :value="b">{{ b }}</option>
        </select>
      </label>
      <label class="field">筛选
        <input v-model="keyword" placeholder="指标或标签" />
      </label>
      <label v-if="!params.reportType" class="field">对比
        <select v-model="compare" @change="load(params)">
          <option value="">不对比</option>
          <option value="1">昨天</option>
          <option value="7">上周</option>
          <option value="baseline">基线</option>
        </select>
      </label>
    </ScopeBar>
    <p v-if="error" class="banner error">{{ error }}</p>
    <template v-else-if="defined.series.length">
      <h3>{{ board ? `看板 ${board}` : '已配置指标' }}</h3>
      <div class="charts wide">
        <Chart v-for="(s, i) in defined.series" :key="`${s.domain}|${s.id}`" :title="`${board ? s.domain + ' · ' : ''}${s.title} ${fixed(s.total)}${s.unit}`" :labels="defined.buckets.map(bucketLabel)" :values="defined.buckets.map(b => s.points[b] ?? null)" :gap="s.custom || s.show === 'avg'" :color="colors[(i + 2) % colors.length]" />
      </div>
      <h3 v-if="!board">原始上报</h3>
    </template>
    <div v-if="!error && !board && items && items.length === 0" class="empty">当前条件下没有业务指标</div>
    <template v-else-if="!error && !board && items">
      <div class="charts wide">
        <Chart v-for="(c, i) in charts" :key="c.key" :title="c.title" :labels="labels" :values="c.values" :compare="c.compare" :gap="c.gap" :color="colors[i % colors.length]" />
      </div>
      <p v-if="rows.length > 40" class="muted">只画出前 40 项，可用筛选缩小范围。</p>
      <DataTable :columns="columns" :rows="rows" />
    </template>
  </section>
</template>
