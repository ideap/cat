<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { useRoute } from 'vue-router'
import { apiGet, errorText, query } from '../api'
import ScopeBar from '../components/ScopeBar.vue'
import DataTable from '../components/DataTable.vue'
import TrendPanel from '../components/TrendPanel.vue'
import TopoGraph from '../components/TopoGraph.vue'
import { callStats, rollup, type Column } from '../columns'
import { scope, type Row } from '../scope'

const props = defineProps<{ kind: 'cross' | 'dependency' | 'matrix' | 'storage' | 'cache' }>()
const heads = {
  cross: ['Cross', '本应用的远程调用与被调用情况，依赖 PigeonCall.app / Call.app、PigeonService.app / Service.app 或 logRemoteCall 埋点'],
  dependency: ['Dependency', '本应用的上游、下游服务以及数据库和缓存依赖'],
  matrix: ['Matrix', '每个入口请求内部调用 RPC、SQL、缓存的次数和耗时占比'],
  storage: ['Storage', '按数据库、缓存、被调服务汇总所有调用方'],
  cache: ['Cache', '缓存命中率来自 Cache.<集群> 事件（名称 键:Hit / 键:Missed）或 Cache.Result 事件']
}
const storages = [{ id: 'SQL', label: '数据库' }, { id: 'Cache', label: '缓存' }, { id: 'RPC', label: '服务' }]
const level = ref('target')
const category = ref('SQL')
const data = ref<Row | null>(null)
const topo = ref<{ nodes: Row[]; edges: Row[] }>({ nodes: [], edges: [] })
const error = ref('')
const params = ref<Record<string, string>>({})
const picked = ref<Row | null>(null)
const version = ref(0)
const word = ref('')
const group = ref('')
const caller = ref<Row | null>(null)
const bar = ref<InstanceType<typeof ScopeBar>>()
const route = useRoute()

watch(() => route.query.domain, d => {
  if (d && params.value.domain && d !== params.value.domain && route.path === `/${props.kind}`) {
    scope.domain = String(d)
    bar.value?.load()
  }
})

function focus(domain: string) {
  scope.domain = domain
  bar.value?.load()
}

const urls = { cross: '/api/reports/cross', matrix: '/api/reports/matrix', dependency: '/api/dependency', storage: '/api/storage', cache: '/api/cache' }

async function load(p: Record<string, string>) {
  error.value = ''
  params.value = p
  picked.value = null
  caller.value = null
  if (!p.domain && props.kind !== 'storage') {
    data.value = { items: [], hits: [], operations: [] }
    return
  }
  try {
    const [result, graph] = await Promise.all([
      apiGet<Row>(query(urls[props.kind], props.kind === 'storage' ? { ...p, type: category.value, keyword: group.value } : p)),
      props.kind === 'dependency' ? apiGet<typeof topo.value>(query('/api/topology', p)) : Promise.resolve(topo.value)
    ])
    data.value = result
    topo.value = graph
    version.value++
  } catch (e) {
    error.value = errorText(e)
  }
}

const crossLevels = [{ id: 'target', label: '按项目' }, { id: 'host', label: '按机器' }, { id: 'name', label: '按方法' }]
function cross(direction: string): { columns: Column[]; rows: Row[] } {
  const keys = word.value ? ['target', 'host', 'name'] : level.value === 'host' ? ['target', 'local', 'host'] : level.value === 'name' ? ['target', 'name'] : ['target']
  const names: Record<string, Column> = {
    target: { key: 'target', label: direction === 'call' ? '服务端应用' : '客户端应用', link: '/cross' },
    local: { key: 'local', label: '本机' },
    host: { key: 'host', label: '对端机器' },
    name: { key: 'name', label: '方法' }
  }
  return { columns: [...keys.map(k => names[k]), ...callStats], rows: rollup((data.value?.items || []).filter((i: Row) => i.type === direction && `${i.name} ${i.host} ${i.local} ${i.target}`.toLowerCase().includes(word.value.toLowerCase())), keys) }
}

const depColumns = (label: string): Column[] => [{ key: 'peer', label }, { key: 'type', label: '类型' }, ...callStats, { key: 'line95', label: '95Line(ms)', format: 'int' }]
const deps = (d: string) => (data.value?.items || []).filter((i: Row) => i.direction === d)

const matrixColumns: Column[] = [
  { key: 'target', label: '入口类型' },
  { key: 'name', label: '入口' },
  { key: 'count', label: '请求数', format: 'int' },
  { key: 'avg', label: 'Avg(ms)', format: 'num' },
  ...['Call', 'SQL', 'Cache'].flatMap(p => [
    { key: `${p}n`, label: `${p} 次/请求`, format: 'num' },
    { key: `${p}t`, label: `${p} 耗时占比`, format: 'pct' }
  ] as Column[])
]
const matrix = computed(() => {
  const items: Row[] = data.value?.items || []
  return items.filter(i => i.type === 'Total').map(t => {
    const row: Row = { ...t }
    for (const p of ['Call', 'SQL', 'Cache']) {
      const part = items.find(i => i.type === p && i.target === t.target && i.name === t.name)
      row[`${p}n`] = part ? part.count / t.count : 0
      row[`${p}t`] = part && t.avg ? Math.min(100, ((part.avg * part.count) / (t.avg * t.count)) * 100) : 0
    }
    return row
  }).sort((a, b) => b.count - a.count)
})

const slowColumn = computed<Column>(() => ({ key: 'longCount', label: `≥${data.value?.longMs}ms`, format: 'int' }))
const storeColumns = computed<Column[]>(() => {
  const named = (data.value?.summary || []).some((s: Row) => s.title || s.group)
  return [
    { key: 'id', label: 'ID' }, ...(named ? [{ key: 'title', label: '名称', href: 'link' }, { key: 'group', label: '分组' }] : []), ...callStats,
    { key: 'line95', label: '95Line(ms)', format: 'int' }, { key: 'line99', label: '99Line(ms)', format: 'int' }, slowColumn.value,
    { key: 'warningAlerts', label: 'Warning', format: 'int', alert: true }, { key: 'errorAlerts', label: 'Error', format: 'int', alert: true }
  ]
})
const detailColumns = computed<Column[]>(() => [{ key: 'target', label: 'ID' }, { key: 'local', label: '调用方', link: '/transaction' }, { key: 'host', label: '机器' }, { key: 'name', label: '操作' }, ...callStats, slowColumn.value])
const details = computed(() => (data.value?.items || []).filter((i: Row) => !picked.value || i.target === picked.value.id))
const hitColumns: Column[] = [{ key: 'type', label: 'Type' }, { key: 'name', label: 'Key' }, { key: 'hit', label: 'Hit', format: 'int' }, { key: 'miss', label: 'Miss', format: 'int' }, { key: 'hitPercent', label: '命中率', format: 'pct' }]
</script>

<template>
  <section class="card">
    <div class="page-head">
      <div>
        <h2>{{ heads[kind][0] }}</h2>
        <p class="muted">{{ heads[kind][1] }}</p>
      </div>
      <div v-if="kind === 'cross'" class="segmented"><button v-for="l in crossLevels" :key="l.id" :class="{ on: level === l.id }" @click="level = l.id">{{ l.label }}</button></div>
      <div v-if="kind === 'storage'" class="segmented"><button v-for="s in storages" :key="s.id" :class="{ on: category === s.id }" @click="category = s.id; group = ''; load(params)">{{ s.label }}</button></div>
    </div>
    <ScopeBar ref="bar" :global="kind === 'storage'" global-label="全部应用" @load="load" @error="e => (error = e)">
      <label v-if="kind === 'cross'" class="field">方法或机器<input v-model="word" placeholder="按方法、机器、应用查找" /></label>
      <label v-if="kind === 'storage' && data?.groups?.length" class="field">分组
        <select v-model="group" @change="load(params)"><option value="">全部</option><option v-for="g in data.groups" :key="g" :value="g">{{ g }}</option></select>
      </label>
    </ScopeBar>
    <p v-if="error" class="banner error">{{ error }}</p>
    <template v-else-if="data">
      <template v-if="kind === 'cross'">
        <TrendPanel v-if="params.reportType && data.items.some((i: Row) => i.type === 'call')" :key="version" report="dependency" type="RPC" name="*" :domain="params.domain" title="对外调用趋势" failures duration />
        <h3>服务端（我调用谁）</h3>
        <DataTable v-bind="cross('call')" logview empty="没有对外调用" />
        <h3>客户端（谁调用我）</h3>
        <DataTable v-bind="cross('service')" logview empty="没有被调用记录" />
      </template>
      <template v-else-if="kind === 'dependency'">
        <div v-if="data.items.length === 0" class="empty">当前条件下没有依赖数据</div>
        <template v-else>
          <TopoGraph :nodes="topo.nodes" :edges="topo.edges" :focus="params.domain" @select="focus" />
          <TrendPanel :key="version" report="dependency" :domain="picked?.direction === 'in' ? picked.peer : params.domain" :type="picked?.type" :name="picked ? (picked.direction === 'in' ? params.domain : picked.peer) : undefined" :title="picked ? `${picked.type} / ${picked.peer}` : '下游总体趋势'" failures duration />
          <h3>下游依赖</h3>
          <DataTable :columns="depColumns('被依赖方')" :rows="deps('out')" logview pickable empty="没有下游依赖" @pick="r => (picked = r)" />
          <h3>上游调用</h3>
          <DataTable :columns="depColumns('调用方')" :rows="deps('in')" logview pickable empty="没有上游调用" @pick="r => (picked = r)" />
        </template>
      </template>
      <DataTable v-else-if="kind === 'matrix'" :columns="matrixColumns" :rows="matrix" logview empty="当前条件下没有Matrix数据" />
      <template v-else-if="kind === 'storage'">
        <DataTable :columns="storeColumns" :rows="data.summary" pickable @pick="r => { picked = r; caller = null }" />
        <template v-if="data.summary.length">
          <h3>调用明细 {{ picked?.id || '' }} <a v-if="picked" href="#" @click.prevent="picked = null">显示全部</a></h3>
          <TrendPanel v-if="caller" report="storage" :domain="caller.local" :type="category" :name="params.reportType ? caller.target : `${caller.target};${caller.host};${caller.name}`" :title="`${caller.local} → ${caller.target}${params.reportType ? '' : ' ' + caller.name}`" failures duration />
          <p v-else class="muted">点击明细里的机器或操作查看调用趋势。</p>
          <DataTable :columns="detailColumns" :rows="details" logview pickable @pick="r => (caller = r)" />
        </template>
      </template>
      <template v-else>
        <h3>命中率</h3>
        <DataTable :columns="hitColumns" :rows="data.hits" empty="没有命中统计" />
        <h3>缓存操作</h3>
        <DataTable :columns="[{ key: 'type', label: 'Type' }, { key: 'name', label: '操作' }, ...callStats]" :rows="data.operations" logview />
      </template>
    </template>
  </section>
</template>
