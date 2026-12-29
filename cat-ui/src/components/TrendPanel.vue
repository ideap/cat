<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { apiGet, errorText, query } from '../api'
import { bucketLabel, scope, type Point, type Trend } from '../scope'
import Chart from './Chart.vue'

const props = defineProps<{ report: string; domain: string; type?: string; name?: string; title: string; duration?: boolean; failures?: boolean; ip?: string }>()
const data = ref<Trend | null>(null)
const compare = ref('')
const error = ref('')

async function load() {
  error.value = ''
  try {
    const reportType = scope.reportType === 'hour' ? '' : scope.reportType
    data.value = await apiGet<Trend>(query('/api/trend', { report: props.report, domain: props.domain, period: scope.period, reportType, type: props.type, name: props.name, ip: props.ip, compare: reportType ? '' : compare.value }))
  } catch (e) {
    error.value = errorText(e)
  }
}
watch(() => [props.report, props.domain, props.type, props.name, props.ip, scope.period, scope.reportType, compare.value], load, { immediate: true })

const labels = computed(() => (data.value?.buckets || []).map(bucketLabel))
const series = (points: Record<string, Point> | undefined, f: (p: Point) => number) => (data.value?.buckets || []).map(b => (points?.[b] ? f(points[b]) : null))
const metrics = computed(() => {
  const list: { title: string; f: (p: Point) => number; color: string; gap?: boolean }[] = [{ title: '次数', f: p => p[0], color: '#0f5fad' }]
  if (props.failures) {
    list.push({ title: '失败数', f: p => p[1], color: '#b42318' })
  }
  if (props.duration) {
    list.push({ title: '平均耗时(ms)', f: p => (p[0] ? p[2] / p[0] : 0), color: '#067647', gap: true })
  }
  return list
})
const empty = computed(() => data.value && Object.keys(data.value.trend?.points || {}).length === 0)
</script>

<template>
  <div class="panel">
    <div class="panel-head">
      <strong>{{ title }}</strong>
      <select v-if="scope.reportType === 'hour' && report !== 'cross' && report !== 'matrix'" v-model="compare">
        <option value="">不对比</option>
        <option value="1">对比昨天</option>
        <option value="7">对比上周</option>
        <option value="baseline">对比基线</option>
      </select>
    </div>
    <p v-if="error" class="banner error">{{ error }}</p>
    <p v-else-if="empty" class="muted">没有曲线数据</p>
    <div v-else-if="data" class="charts">
      <Chart v-for="m in metrics" :key="m.title" :title="m.title" :labels="labels" :color="m.color" :gap="m.gap" :values="series(data.trend?.points, m.f)" :compare="compare ? series(data.trend?.compare, m.f) : []" />
    </div>
  </div>
</template>
