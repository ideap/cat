<script setup lang="ts">
import { computed, ref } from 'vue'
import { apiGet, errorText, query } from '../api'
import ScopeBar from '../components/ScopeBar.vue'
import DataTable from '../components/DataTable.vue'
import { callStats, counts, type Column } from '../columns'
import type { Row } from '../scope'

const app = (link: string): Column => ({ key: 'domain', label: '应用', link })
const avail: Column[] = [app('/cross'), ...callStats, { key: 'availability', label: '可用率', format: 'pct' }]
const tabs: { id: string; label: string; note: string; columns: Column[]; logview?: boolean }[] = [
  { id: 'service', label: '服务端', note: '各应用 Service / PigeonService 可用率，低者在前', columns: avail, logview: true },
  { id: 'client', label: '客户端', note: '各应用 Call / PigeonCall 可用率，低者在前', columns: avail, logview: true },
  {
    id: 'heavy', label: '重请求', note: '单次请求内部调用耗时最高的入口', logview: true,
    columns: [app('/matrix'), { key: 'type', label: '入口类型' }, { key: 'name', label: '入口' }, { key: 'part', label: '内部调用' }, { key: 'calls', label: '请求数', format: 'int' }, { key: 'ratio', label: '次/请求', format: 'num' }, { key: 'perCall', label: '耗时/请求(ms)', format: 'num' }]
  },
  {
    id: 'utilization', label: '资源利用率', note: '入口（URL 和 Service）流量与心跳里的负载、GC 均值',
    columns: [app('/heartbeat'), { key: 'machines', label: '机器数', format: 'int' }, counts[0], { key: 'qps', label: 'QPS', format: 'num' }, { key: 'qpsPerMachine', label: '单机 QPS', format: 'num' }, { key: 'load', label: 'Load', format: 'num' }, { key: 'youngGc', label: 'YoungGC', format: 'num' }, { key: 'oldGc', label: 'OldGC', format: 'num' }]
  },
  { id: 'jar', label: 'Jar 包', note: '从心跳上报的 Java classpath 里解析；Java 客户端只在 URLClassLoader 下采集', columns: [app('/heartbeat'), { key: 'jar', label: 'Jar' }, { key: 'version', label: '版本' }, { key: 'ips', label: '机器' }] },
  { id: 'alert', label: '告警统计', note: '所选周期内触发的告警次数', columns: [app('/alert'), { key: 'rule', label: '规则' }, { key: 'source', label: '来源' }, { key: 'warning', label: 'Warning', format: 'int' }, { key: 'error', label: 'Error', format: 'int', alert: true }, counts[0]] }
]

const type = ref('service')
const keyword = ref('')
const rows = ref<Row[] | null>(null)
const error = ref('')
const params = ref<Record<string, string>>({})
const tab = computed(() => tabs.find(t => t.id === type.value)!)

async function load(p: Record<string, string>) {
  error.value = ''
  params.value = p
  const asked = type.value
  try {
    const result = await apiGet<{ items: Row[] }>(query('/api/statistics', { ...p, type: asked, keyword: asked === 'jar' ? keyword.value : '' }))
    if (asked === type.value) {
      rows.value = result.items
    }
  } catch (e) {
    error.value = errorText(e)
  }
}

function open(id: string) {
  type.value = id
  rows.value = null
  load(params.value)
}
</script>

<template>
  <section class="card">
    <div class="page-head">
      <div>
        <h2>统计排行</h2>
        <p class="muted">{{ tab.note }}</p>
      </div>
      <div class="segmented"><button v-for="t in tabs" :key="t.id" :class="{ on: type === t.id }" @click="open(t.id)">{{ t.label }}</button></div>
    </div>
    <ScopeBar global @load="load" @error="e => (error = e)">
      <label v-if="type === 'jar'" class="field">Jar 名称<input v-model="keyword" @keyup.enter="load(params)" /></label>
    </ScopeBar>
    <p v-if="error" class="banner error">{{ error }}</p>
    <DataTable v-else-if="rows" :key="type" :columns="tab.columns" :rows="rows" :logview="tab.logview" />
  </section>
</template>
