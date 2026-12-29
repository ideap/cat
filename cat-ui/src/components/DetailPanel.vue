<script setup lang="ts">
import { computed, onMounted, ref } from 'vue'
import { apiGet, errorText, fixed, query } from '../api'
import { callStats, counts } from '../columns'
import type { Row } from '../scope'
import Chart from './Chart.vue'
import DataTable from './DataTable.vue'

const props = defineProps<{ report: string; params: Record<string, string>; type: string; name: string; ip: string }>()
const emit = defineEmits<{ (e: 'machine', ip: string): void }>()
const d = ref<Row | null>(null)
const error = ref('')
const timed = props.report === 'transaction'

onMounted(async () => {
  try {
    d.value = await apiGet(query('/api/detail', { ...props.params, report: props.report, type: props.type, name: props.name, ip: props.ip }))
  } catch (e) {
    error.value = errorText(e)
  }
})

const lines = [['line50', '50'], ['line90', '90'], ['line95', '95'], ['line99', '99'], ['line999', '99.9'], ['line9999', '99.99']]
const facts = computed(() => {
  const s = d.value!.summary
  return [['Count', s.count], ['Fail', s.failCount], ...(timed ? [['Avg(ms)', s.avg], ['Std(ms)', s.std], ...lines.map(([k, l]) => [`${l}Line`, s[k]])] : [])]
})
const bars = computed(() => {
  const all = Object.entries<number>(d.value?.distribution || {}).map(([k, n]) => ({ ms: Number(k), n })).sort((a, b) => a.ms - b.ms)
  const top = Math.max(1, ...all.map(b => b.n))
  const sum = all.reduce((s, b) => s + b.n, 0) || 1
  return all.map(b => ({ ...b, width: (b.n / top) * 100, share: (b.n / sum) * 100 }))
})
const minutes = Array.from({ length: 60 }, (_, i) => String(i))
const tp = (k: string) => minutes.map(m => d.value?.tp[m]?.[k] ?? null)
const view = (id: string) => ({ path: '/logview', query: { messageId: id } })
</script>

<template>
  <p v-if="error" class="banner error">{{ error }}</p>
  <div v-else-if="d" class="panel detail">
    <div class="panel-head">
      <strong>统计明细</strong>
      <span class="actions">
        <router-link v-if="d.failMessageId" :to="view(d.failMessageId)">失败样本</router-link>
        <router-link v-if="timed && d.longestMessageId" :to="view(d.longestMessageId)">最慢样本</router-link>
      </span>
    </div>
    <div class="facts"><div v-for="[k, v] in facts" :key="k"><span>{{ k }}</span><b>{{ fixed(v) }}</b></div></div>
    <div class="charts wide">
      <div v-if="timed && bars.length" class="board">
        <strong>耗时分布(ms)</strong>
        <div v-for="b in bars" :key="b.ms" class="bar"><span>≤{{ b.ms }}</span><div><i :style="{ width: `${b.width}%` }" /></div><b>{{ b.n }}（{{ fixed(b.share, 1) }}%）</b></div>
      </div>
      <Chart v-if="Object.keys(d.tp).length" title="每分钟 99Line（虚线 95Line）" :labels="minutes.map(m => `${m.padStart(2, '0')}分`)" :values="tp('line99')" :compare="tp('line95')" compare-label="95Line" color="#7c3aed" gap />
      <div v-if="d.codes.length">
        <strong>失败状态码</strong>
        <DataTable :columns="[{ key: 'code', label: '状态码' }, { key: 'count', label: '次数', format: 'int' }]" :rows="d.codes" />
      </div>
    </div>
    <template v-if="d.machines.length">
      <h3>机器分布</h3>
      <div class="scroll"><DataTable :columns="[{ key: 'ip', label: '机器' }, ...(timed ? callStats : counts)]" :rows="d.machines" logview pickable @pick="r => emit('machine', r.ip)" /></div>
    </template>
  </div>
</template>
