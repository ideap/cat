<script setup lang="ts">
import { computed, ref } from 'vue'
import { apiGet, errorText, query } from '../api'
import ScopeBar from '../components/ScopeBar.vue'
import TrendPanel from '../components/TrendPanel.vue'
import DataTable from '../components/DataTable.vue'
import Chart from '../components/Chart.vue'
import ReportView from './ReportView.vue'
import type { Row } from '../scope'

const classic = ref(false)
const bar = ref<InstanceType<typeof ScopeBar> | null>(null)
const data = ref<Row | null>(null)
const error = ref('')
const params = ref<Record<string, string>>({})
const ip = ref('')
const ipGroups = ref<string[]>([])
const type = ref('')
const name = ref('')
const thread = ref('')
const threshold = ref('')
const minute = ref('')
const more = ref(false)
const version = ref(0)

async function load(p: Record<string, string>) {
  error.value = ''
  if (p.domain !== params.value.domain) [ip.value, type.value, name.value, thread.value, threshold.value] = ['', '', '', '', '']
  if (p.reportType) thread.value = ''
  params.value = p
  minute.value = ''
  try {
    if (!p.domain) {
      data.value = { items: [], ips: [], tiers: {}, machines: [], threads: [], allThreads: {}, minutes: {} }
      return
    }
    const [d, ops] = await Promise.all([
      apiGet<Row>(query('/api/problems', { ...p, ip: ip.value, type: type.value, name: name.value, thread: thread.value, threshold: threshold.value })),
      apiGet<Row>('/api/ops').catch(() => ({ domainGroups: {} }) as Row)
    ])
    data.value = d
    ipGroups.value = Object.keys(ops.domainGroups[p.domain] || {})
    version.value++
  } catch (e) {
    error.value = errorText(e)
  }
}

function pick(t: string, n = '') {
  if (t !== type.value) threshold.value = ''
  type.value = t
  name.value = n
  load(params.value)
}

function set(byIp: boolean, value: string) {
  if (byIp) ip.value = value
  else thread.value = value
  load(params.value)
}

const groups = computed(() => {
  const out = new Map<string, { type: string; total: number; rows: Row[] }>()
  for (const i of data.value?.items || []) {
    const g = out.get(i.type) || { type: i.type, total: 0, rows: [] as Row[] }
    g.total += i.count
    g.rows.push(i)
    out.set(i.type, g)
  }
  return [...out.values()].sort((a, b) => Number(b.type === 'error') - Number(a.type === 'error'))
})
const tiers = computed<number[]>(() => data.value?.tiers[type.value] || [])
const tierText = (i: Row) => Object.entries(i.tiers).map(([t, n]) => `≥${t}ms ×${n}`).join('，')
const slots = Array.from({ length: 60 }, (_, i) => String(i))
const perMinute = computed(() => slots.map(m => data.value?.minutes[m]?.count || 0))
const active = computed(() => slots.filter(m => data.value?.minutes[m]))
const slice = (label: string) => [{ key: 'name', label }, { key: 'count', label: '次数', format: 'int' as const }]
const withSample = (list: Row[]) => list.map(r => ({ ...r, sampleMessageId: r.messageIds[0] }))
</script>

<template>
  <ReportView v-if="classic" kind="problem" title="Problem">
    <button class="plain" @click="classic = false">返回分类视图</button>
  </ReportView>
  <section v-else class="card">
    <div class="page-head">
      <div>
        <h2>Problem</h2>
        <p class="muted">按异常、失败事务类型和分级慢调用归类，点击分类或名称下钻</p>
      </div>
      <button class="plain" @click="classic = true">简表视图</button>
    </div>
    <ScopeBar ref="bar" @load="load" @error="e => (error = e)">
      <label class="field">机器
        <select v-model="ip" @change="bar?.load()">
          <option value="">全部</option>
          <option v-for="g in ipGroups" :key="g" :value="`group:${g}`">分组 {{ g }}</option>
          <option v-for="m in data?.ips || []" :key="m" :value="m">{{ m }}</option>
        </select>
      </label>
      <label v-if="!params.reportType" class="field">线程组
        <select v-model="thread" @change="bar?.load()">
          <option value="">全部</option>
          <option v-for="(n, t) in data?.allThreads || {}" :key="t" :value="t">{{ t }}（{{ n }}）</option>
        </select>
      </label>
      <label v-if="tiers.length && !thread" class="field">慢调用阈值
        <select v-model="threshold" @change="bar?.load()">
          <option value="">全部分档</option>
          <option v-for="t in tiers" :key="t" :value="String(t)">≥ {{ t }} ms</option>
        </select>
      </label>
    </ScopeBar>
    <p v-if="error" class="banner error">{{ error }}</p>
    <template v-else-if="data">
      <p v-if="type" class="meta">
        <a href="#" @click.prevent="pick('')">全部分类</a><span>/</span><a href="#" @click.prevent="pick(type)">{{ type }}</a>
        <template v-if="name"><span>/</span><b>{{ name }}</b></template>
      </p>
      <div v-if="!data.items.length" class="empty">当前条件下没有Problem数据<template v-if="!type">。旧数据可在简表视图查看</template></div>
      <template v-else>
        <div v-if="!params.reportType && active.length" class="panel">
          <Chart :title="`${type ? (name ? `${type} / ${name}` : type) : '全部问题'} 每分钟分布`" :labels="slots.map(m => `${m.padStart(2, '0')}分`)" :values="perMinute" color="#b42318" />
          <div class="slots">
            <a v-for="m in active" :key="m" href="#" :class="{ on: minute === m }" @click.prevent="minute = minute === m ? '' : m">{{ m.padStart(2, '0') }}′<b>{{ data.minutes[m].count }}</b></a>
          </div>
          <table v-if="minute"><tbody><tr><td class="links">
            <router-link v-for="id in data.minutes[minute].messageIds || []" :key="id" class="chip mono" :title="id" :to="{ path: '/logview', query: { messageId: id } }">{{ id.split('-').slice(-1)[0] }}</router-link>
          </td></tr></tbody></table>
        </div>
        <TrendPanel v-else-if="params.reportType && type && type !== 'heartbeat'" :key="version" report="issue" :domain="params.domain" :ip="ip" :type="type" :name="name || '*'" :title="`${type} / ${name || '全部'}`" />
        <div v-if="type" class="charts wide split gaps">
          <div><h3>机器分布</h3><div class="scroll"><DataTable :columns="slice('机器')" :rows="withSample(data.machines)" pickable logview @pick="r => set(true, r.name)" /></div></div>
          <div v-if="data.threads.length"><h3>线程组分布</h3><div class="scroll"><DataTable :columns="slice('线程组')" :rows="withSample(data.threads)" pickable logview @pick="r => set(false, r.name)" /></div></div>
        </div>
        <div class="table-wrap">
          <table class="report">
            <thead><tr><th>分类</th><th class="num">合计</th><th>Name</th><th class="num">Count</th><th>分档</th><th>Logview</th></tr></thead>
            <tbody v-for="g in groups" :key="g.type">
              <tr v-for="(i, k) in g.rows.slice(0, type || more ? 1000 : 10)" :key="i.name">
                <template v-if="k === 0">
                  <td :rowspan="Math.min(g.rows.length, type || more ? 1000 : 10)"><a href="#" @click.prevent="pick(g.type)">{{ g.type }}</a></td>
                  <td class="num" :rowspan="Math.min(g.rows.length, type || more ? 1000 : 10)">{{ g.total }}</td>
                </template>
                <td><a href="#" @click.prevent="pick(g.type, i.name)">{{ i.name || '(空)' }}</a></td>
                <td class="num">{{ i.count }}</td>
                <td>{{ g.type.startsWith('long-') && !thread ? tierText(i) : '-' }}</td>
                <td class="links"><router-link v-for="id in i.messageIds" :key="id" class="chip mono" :title="id" :to="{ path: '/logview', query: { messageId: id } }">{{ id.split('-').slice(-1)[0] }}</router-link></td>
              </tr>
            </tbody>
          </table>
        </div>
        <p v-if="!type && !more && groups.some(g => g.rows.length > 10)"><a href="#" @click.prevent="more = true">每类只显示前 10 项，展开全部</a></p>
      </template>
    </template>
  </section>
</template>
