<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref } from 'vue'
import { apiGet, apiPost, errorText, query } from '../api'
import ScopeBar from '../components/ScopeBar.vue'
import Chart from '../components/Chart.vue'
import DataTable from '../components/DataTable.vue'
import type { Column } from '../columns'
import { bucketLabel, can, scope, type Point, type Row } from '../scope'

const props = defineProps<{ kind: 'state' | 'cluster' | 'overload' }>()
const heads = {
  state: ['State', 'CAT 服务端自监控：所选周期内各节点和各应用的接入量，以及节点启动以来的累计'],
  cluster: ['集群', '共享同一 MySQL 的节点每 5 秒登记一次，20 秒无心跳视为离线'],
  overload: ['报表容量', '所选周期内已落库、体积最大的 1000 份报表']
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
    timer = window.setInterval(() => {
      load()
      if (props.kind === 'state' && scope.follow && past.value) loadPast(asked.value)
    }, 10000)
  }
})
onUnmounted(() => clearInterval(timer))

const live = computed(() => (state.value?.nodes || []).filter(n => n.alive))
const sum = (k: string) => live.value.reduce((s, n) => s + n.stats[k], 0)
const past = ref<Row | null>(null)
const asked = ref<Record<string, string>>({})
const node = ref('')
const system = ref<Row | null>(null)
const note = ref('')

async function loadPast(p: Record<string, string>) {
  asked.value = p
  error.value = ''
  try {
    past.value = await apiGet(query('/api/state/history', { period: p.period, reportType: p.reportType }))
  } catch (e) {
    error.value = errorText(e)
  }
}

async function inspect(action?: () => Promise<string>) {
  try {
    note.value = action ? await action() : ''
    system.value = await apiGet('/api/system')
  } catch (e) {
    error.value = errorText(e)
  }
}
const checkpoint = () => inspect(async () => {
  const c = await apiPost<Row>('/api/system/checkpoint', {})
  return `已写入 ${c.written} 份应用小时报表，失败 ${c.failed} 份`
})

const labels = computed(() => (past.value?.buckets || []).map(bucketLabel))
const chosen = computed<Row[]>(() => (past.value?.nodes || []).filter((n: Row) => !node.value || n.node === node.value))
const line = (key: string, i: number, scale = 1) => (past.value?.buckets || []).map((b: string) => chosen.value.reduce((s, n) => s + (n[key]?.[b]?.[i] || 0), 0) / scale)
const delays = computed(() => (past.value?.buckets || []).map((b: string) => {
  const [n, , t] = chosen.value.reduce<Point>((s, c) => [s[0] + (c.delay?.[b]?.[0] || 0), 0, s[2] + (c.delay?.[b]?.[2] || 0)], [0, 0, 0])
  return n ? t / n : null
}))
const nodes = computed(() => (state.value?.nodes || []).map(n => ({
  ...n, ...n.stats, mb: mb(n.stats.bytes), lost: n.stats.lostDecode + n.stats.lostTime, role: !n.alive ? '离线' : n.leader ? '在线（主）' : '在线',
  health: n.alive ? 'ok' : 'error', roles: n.stats.roles.join(', ') || 'console', leading: n.stats.leading.join(', ') || '-', started: clock(n.stats.startedMs), seen: clock(n.seenMs)
})))
const domains = computed(() => {
  const out = new Map<string, Row>()
  for (const d of past.value?.domains || []) {
    if (node.value && d.node !== node.value) continue
    const r = out.get(d.domain) || { domain: d.domain, count: 0, bytes: 0, on: [] }
    r.count += d.received
    r.bytes += d.bytes
    r.mb = mb(r.bytes)
    r.on.push(d.node)
    out.set(d.domain, r)
  }
  return [...out.values()].sort((a, b) => b.count - a.count)
})
const pastColumns: Column[] = [
  { key: 'node', label: '节点' }, { key: 'received', label: '接收', format: 'int' }, { key: 'mb', label: '流量(MB)', format: 'num' },
  { key: 'lost', label: '丢失', format: 'int', alert: true }, { key: 'logviewDropped', label: 'Logview 丢弃', format: 'int', alert: true }, { key: 'avgDelay', label: '平均上报延迟(ms)', format: 'num' }
]
const threadColumns: Column[] = [{ key: 'id', label: '线程' }, { key: 'name', label: '名称' }, { key: 'state', label: '状态' }, { key: 'wait', label: '等待位置' }, { key: 'switches', label: '主动切换' }]

const trafficColumns: Column[] = [
  { key: 'nodeId', label: '节点' }, { key: 'connections', label: '连接数', format: 'int' }, { key: 'received', label: '接收', format: 'int' },
  { key: 'mb', label: '流量(MB)', format: 'num' }, { key: 'lostDecode', label: '解码失败', format: 'int', alert: true },
  { key: 'lostTime', label: '时间越界', format: 'int', alert: true }, { key: 'blocked', label: '已过滤', format: 'int' }, { key: 'logviewDropped', label: 'Logview 丢弃', format: 'int', alert: true }
]
const domainColumns: Column[] = [{ key: 'domain', label: '应用', link: '/transaction' }, { key: 'count', label: '消息数', format: 'int' }, { key: 'mb', label: '流量(MB)', format: 'num' }, { key: 'on', label: '接入节点' }]
const nodeColumns: Column[] = [
  { key: 'nodeId', label: '节点' }, { key: 'role', label: '状态' }, { key: 'roles', label: '角色' }, { key: 'leading', label: '当前执行' }, { key: 'ip', label: 'IP' }, { key: 'tcpPort', label: 'TCP', format: 'int' }, { key: 'httpUrl', label: 'HTTP' },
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
    <ScopeBar v-if="kind === 'state'" global @load="loadPast" @error="e => (error = e)">
      <label v-if="past?.nodes.length" class="field">节点<select v-model="node"><option value="">全部</option><option v-for="n in past.nodes" :key="n.node" :value="n.node">{{ n.node }}</option></select></label>
    </ScopeBar>
    <p v-if="error" class="banner error">{{ error }}</p>
    <DataTable v-else-if="kind === 'overload' && capacity" :columns="capacityColumns" :rows="capacity" empty="当前周期还没有落库的报表" />
    <template v-else-if="state && kind === 'state'">
      <template v-if="past">
        <div class="stats four">
          <div class="stat"><span>接收消息</span><strong>{{ chosen.reduce((s, n) => s + n.received, 0) }}</strong></div>
          <div class="stat"><span>接收流量</span><strong>{{ mb(chosen.reduce((s, n) => s + n.bytes, 0)) }} MB</strong></div>
          <div class="stat"><span>丢失</span><strong>{{ chosen.reduce((s, n) => s + n.lost, 0) }}</strong></div>
          <div class="stat"><span>当前在线节点 / 连接</span><strong>{{ live.length }} / {{ sum('connections') }}</strong></div>
        </div>
        <div class="charts">
          <Chart title="消息数" :labels="labels" :values="line('traffic', 0)" />
          <Chart title="流量(KB)" :labels="labels" :values="line('traffic', 2, 1024)" color="#067647" />
          <Chart title="丢失" :labels="labels" :values="line('traffic', 1)" color="#b42318" />
          <Chart title="平均上报延迟(ms)" :labels="labels" :values="delays" color="#7c3aed" gap />
        </div>
        <h3>周期内节点</h3>
        <DataTable :columns="pastColumns" :rows="chosen.map(n => ({ ...n, mb: mb(n.bytes) }))" />
      </template>
      <h3>应用流量</h3>
      <DataTable :columns="domainColumns" :rows="domains" />
      <h3>启动以来累计</h3>
      <DataTable :columns="trafficColumns" :rows="nodes" />
    </template>
    <template v-else-if="state && kind === 'cluster'">
      <p v-if="!state.clustered" class="banner warn">当前是单机模式。多个节点共用同一个数据库，并各自设置唯一的 CAT_NODE_ID 后组成集群。</p>
      <p v-else class="muted">job、alarm 各由具备该角色的一个在线节点执行。其他节点的实时报表会即时合并，节点不可达时改用已落库的数据；Logview 可在任意节点查询。</p>
      <DataTable :columns="nodeColumns" :rows="nodes" />
      <h3>指定路由</h3>
      <p class="muted">客户端路由优先下发指定节点，其余按应用名稳定打散。在 <router-link to="/config">配置</router-link> 页修改。</p>
      <DataTable :columns="[{ key: 'domain', label: '应用' }, { key: 'nodes', label: '优先节点' }]" :rows="pinned" empty="没有指定路由" />
      <template v-if="can('system:ops:query')">
        <h3>本节点运维</h3>
        <div class="form-actions gaps"><button class="plain" @click="inspect()">查看进程与线程</button><button v-if="can('system:ops:update')" class="plain" @click="checkpoint">立即落库</button></div>
        <p v-if="note" class="banner ok">{{ note }}</p>
        <template v-if="system">
          <div class="facts">
            <div><span>版本</span><b>{{ system.version }}</b></div><div><span>PID</span><b>{{ system.pid }}</b></div><div><span>内存</span><b>{{ system.memory || '-' }}</b></div>
            <div><span>打开文件</span><b>{{ system.openFiles }}</b></div><div><span>工作线程 / 任务</span><b>{{ system.workers }} / {{ system.tasks }}</b></div>
            <div><span>排队任务</span><b>{{ system.queued }}</b></div><div><span>内存中的小时报表</span><b>{{ system.liveHours }}</b></div><div><span>SMTP</span><b>{{ system.smtp ? '已配置' : '未配置' }}</b></div>
          </div>
          <div class="scroll"><DataTable :columns="threadColumns" :rows="system.threads" empty="当前系统不提供线程信息" /></div>
        </template>
      </template>
    </template>
  </section>
</template>
