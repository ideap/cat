<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref } from 'vue'
import { apiGet, errorText, query } from '../api'
import ScopeBar from '../components/ScopeBar.vue'
import Chart from '../components/Chart.vue'
import DataTable from '../components/DataTable.vue'
import type { Column } from '../columns'
import type { Row } from '../scope'

const props = defineProps<{ kind: 'state' | 'cluster' | 'overload' }>()
const heads = {
  state: ['State', 'CAT 服务端自监控，计数从节点启动开始累计'],
  cluster: ['集群', '共享同一 MySQL 的节点每 5 秒登记一次，20 秒无心跳视为离线'],
  overload: ['报表容量', '所选周期内已落库、体积最大的 200 份报表']
}
const state = ref<{ clustered: boolean; nodes: Row[] } | null>(null)
const pinned = ref<Row[]>([])
const capacity = ref<Row[] | null>(null)
const error = ref('')
let timer = 0

const mb = (b: number) => Math.round((b / 1048576) * 100) / 100
const clock = (ms: number) => (ms ? new Date(ms).toLocaleString() : '-')

async function load() {
  try {
    state.value = await apiGet('/api/state')
    if (props.kind === 'cluster') {
      pinned.value = (await apiGet<{ projects: Row[] }>('/api/ops')).projects.filter(p => p.nodes.length)
    }
    error.value = ''
  } catch (e) {
    error.value = errorText(e)
  }
}

async function loadCapacity(p: Record<string, string>) {
  error.value = ''
  try {
    capacity.value = (await apiGet<{ items: Row[] }>(query('/api/overload', p))).items.map(i => ({ ...i, kb: i.bytes / 1024, node: i.node || '-' }))
  } catch (e) {
    error.value = errorText(e)
  }
}

onMounted(() => {
  if (props.kind !== 'overload') {
    load()
    timer = window.setInterval(load, 10000)
  }
})
onUnmounted(() => clearInterval(timer))

const live = computed(() => (state.value?.nodes || []).filter(n => n.alive))
const sum = (k: string) => live.value.reduce((s, n) => s + n.stats[k], 0)
const traffic = computed(() => {
  const end = Math.floor(Date.now() / 60000) * 60000
  const slots = Array.from({ length: 60 }, (_, i) => [end - (59 - i) * 60000, 0, 0, 0])
  for (const n of live.value) {
    for (const t of n.stats.traffic) {
      const slot = slots[59 - Math.round((end - t[0]) / 60000)]
      if (slot) for (let k = 1; k < 4; k++) slot[k] += t[k]
    }
  }
  return slots
})
const labels = computed(() => traffic.value.map(t => new Date(t[0]).toTimeString().slice(0, 5)))
const nodes = computed(() => (state.value?.nodes || []).map(n => ({
  ...n, ...n.stats, mb: mb(n.stats.bytes), lost: n.stats.lostDecode + n.stats.lostTime, role: !n.alive ? '离线' : n.leader ? '在线（主）' : '在线',
  health: n.alive ? 'ok' : 'error', started: clock(n.stats.startedMs), seen: clock(n.seenMs)
})))
const domains = computed(() => {
  const out = new Map<string, Row>()
  for (const n of live.value) {
    for (const [domain, [count, bytes]] of Object.entries<[number, number]>(n.stats.domains)) {
      const r = out.get(domain) || { domain, count: 0, bytes: 0, on: [] }
      r.count += count
      r.bytes += bytes
      r.mb = mb(r.bytes)
      r.on.push(n.nodeId)
      out.set(domain, r)
    }
  }
  return [...out.values()].sort((a, b) => b.count - a.count)
})

const trafficColumns: Column[] = [
  { key: 'nodeId', label: '节点' }, { key: 'connections', label: '连接数', format: 'int' }, { key: 'received', label: '接收', format: 'int' },
  { key: 'mb', label: '流量(MB)', format: 'num' }, { key: 'lostDecode', label: '解码失败', format: 'int', alert: true },
  { key: 'lostTime', label: '时间越界', format: 'int', alert: true }, { key: 'blocked', label: '已过滤', format: 'int' }, { key: 'logviewDropped', label: 'Logview 丢弃', format: 'int', alert: true }
]
const domainColumns: Column[] = [{ key: 'domain', label: '应用', link: '/transaction' }, { key: 'count', label: '消息数', format: 'int' }, { key: 'mb', label: '流量(MB)', format: 'num' }, { key: 'on', label: '接入节点' }]
const nodeColumns: Column[] = [
  { key: 'nodeId', label: '节点' }, { key: 'role', label: '状态' }, { key: 'ip', label: 'IP' }, { key: 'tcpPort', label: 'TCP', format: 'int' }, { key: 'httpUrl', label: 'HTTP' },
  { key: 'connections', label: '连接数', format: 'int' }, { key: 'started', label: '启动时间' }, { key: 'seen', label: '最近心跳' }
]
const capacityColumns: Column[] = [{ key: 'domain', label: '应用' }, { key: 'name', label: '报表' }, { key: 'span', label: '周期' }, { key: 'period', label: '时间' }, { key: 'node', label: '节点' }, { key: 'kb', label: '大小(KB)', format: 'num' }]
</script>

<template>
  <section class="card">
    <div class="page-head">
      <div>
        <h2>{{ heads[kind][0] }}</h2>
        <p class="muted">{{ heads[kind][1] }}</p>
      </div>
    </div>
    <ScopeBar v-if="kind === 'overload'" global global-label="全部应用" @load="loadCapacity" @error="e => (error = e)" />
    <p v-if="error" class="banner error">{{ error }}</p>
    <DataTable v-else-if="kind === 'overload' && capacity" :columns="capacityColumns" :rows="capacity" empty="当前周期还没有落库的报表" />
    <template v-else-if="state && kind === 'state'">
      <div class="stats four">
        <div class="stat"><span>在线节点 / 连接</span><strong>{{ live.length }} / {{ sum('connections') }}</strong></div>
        <div class="stat"><span>接收消息</span><strong>{{ sum('received') }}</strong></div>
        <div class="stat"><span>接收流量</span><strong>{{ mb(sum('bytes')) }} MB</strong></div>
        <div class="stat"><span>丢失</span><strong>{{ sum('lostDecode') + sum('lostTime') }}</strong></div>
      </div>
      <div class="charts">
        <Chart title="每分钟消息数" :labels="labels" :values="traffic.map(t => t[1])" />
        <Chart title="每分钟流量(KB)" :labels="labels" :values="traffic.map(t => t[2] / 1024)" color="#067647" />
        <Chart title="每分钟丢失" :labels="labels" :values="traffic.map(t => t[3])" color="#b42318" />
      </div>
      <h3>节点</h3>
      <DataTable :columns="trafficColumns" :rows="nodes" />
      <h3>应用流量</h3>
      <DataTable :columns="domainColumns" :rows="domains" />
    </template>
    <template v-else-if="state && kind === 'cluster'">
      <p v-if="!state.clustered" class="banner warn">当前是单机模式。多个节点共用同一个数据库，并各自设置唯一的 CAT_NODE_ID 后组成集群。</p>
      <p v-else class="muted">主节点负责告警检查和历史报表合并。其他节点的数据在落库后可见，Logview 可在任意节点查询。</p>
      <DataTable :columns="nodeColumns" :rows="nodes" />
      <h3>指定路由</h3>
      <p class="muted">客户端路由优先下发指定节点，其余按应用名稳定打散。在 <router-link to="/config">配置</router-link> 页修改。</p>
      <DataTable :columns="[{ key: 'domain', label: '应用' }, { key: 'nodes', label: '优先节点' }]" :rows="pinned" empty="没有指定路由" />
    </template>
  </section>
</template>
