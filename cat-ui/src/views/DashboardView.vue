<script setup lang="ts">
import { computed, ref } from 'vue'
import { apiGet, errorText, fixed, query } from '../api'
import ScopeBar from '../components/ScopeBar.vue'
import Chart from '../components/Chart.vue'
import { scope, type Row } from '../scope'

const labels = Array.from({ length: 60 }, (_, i) => `${String(i).padStart(2, '0')}分`)
const items = ref<Row[] | null>(null)
const overview = ref<Row>({})
const hourly = ref(true)
const error = ref('')
const group = ref('')

async function load({ period, reportType }: Record<string, string>) {
  error.value = ''
  hourly.value = !reportType
  current.value = scope.follow
  try {
    const [top, o] = await Promise.all([apiGet<{ items: Row[] }>(query('/api/top', { period, reportType })), apiGet<Row>(query('/api/overview', { period, reportType }))])
    items.value = top.items
    range.value = period
    health.value = null
    overview.value = o
  } catch (e) {
    error.value = errorText(e)
  }
}

const groups = computed(() => [...new Set((items.value || []).map(i => i.group as string).filter(Boolean))])
const shown = computed(() => (items.value || []).filter(i => !group.value || i.group === group.value))
const failing = computed(() => shown.value.filter(i => i.errors > 0))
const current = ref(false)
const total = computed(() => {
  const sums: (number | null)[] = labels.map((_, m) => shown.value.reduce((s, i) => s + i.minutes[m], 0))
  if (!current.value) return sums
  const last = Math.max(new Date().getMinutes(), sums.reduce<number>((l, n, m) => (n ? m : l), 0))
  return sums.map((n, m) => (m > last ? null : n))
})
const peak = computed(() => Math.max(1, ...failing.value.flatMap(i => i.minutes)))
const level = (n: number) => (n === 0 ? '' : n / peak.value > 0.6 ? 'l3' : n / peak.value > 0.25 ? 'l2' : 'l1')
const range = ref('')
const health = ref<Row | null>(null)
const kinds = ['url', 'service', 'sql', 'call', 'cache']
const names: Record<string, string> = { url: 'URL', service: 'Service', sql: 'SQL', call: 'Call', cache: 'Cache' }
const slow = computed(() => kinds.some(k => shown.value.some(i => i.long?.[`long-${k}`])))
const hosts = (i: Row) => Object.entries<number>(i.machines || {}).sort((a, b) => b[1] - a[1]).slice(0, 3)

async function inspect(domain: string) {
  try {
    health.value = await apiGet(query('/api/health', { domain, minutes: '60', period: current.value ? '' : range.value }))
    window.scrollTo({ top: 0 })
  } catch (e) {
    error.value = errorText(e)
  }
}
const checked = computed(() => kinds.filter(k => health.value?.metrics[k].some((m: Row) => m.count)))

const to = (path: string, domain: string) => ({ path, query: { domain } })
</script>

<template>
  <section class="card">
    <div class="page-head">
      <div>
        <h2>Dashboard</h2>
        <p class="muted">全站异常大盘和应用入口</p>
      </div>
    </div>
    <ScopeBar global @load="load" @error="e => (error = e)">
      <label v-if="groups.length" class="field">分组
        <select v-model="group">
          <option value="">全部</option>
          <option v-for="g in groups" :key="g" :value="g">{{ g }}</option>
        </select>
      </label>
    </ScopeBar>
    <p v-if="error" class="banner error">{{ error }}</p>
    <template v-else-if="items">
      <div class="stats four">
        <div class="stat"><span>应用数</span><strong>{{ shown.length }}</strong></div>
        <div class="stat"><span>异常数</span><strong :class="{ fail: failing.length }">{{ shown.reduce((s, i) => s + i.errors, 0) }}</strong></div>
        <div class="stat"><span>本节点已接收</span><strong>{{ overview.received }}</strong></div>
        <div class="stat"><span>本节点丢失</span><strong>{{ overview.lost }}</strong></div>
      </div>
      <div v-if="health" class="panel">
        <div class="panel-head">
          <strong>{{ health.domain }} {{ current ? '最近 60 分钟' : '该小时' }}健康度</strong>
          <button class="plain" @click="health = null">关闭</button>
        </div>
        <div class="facts">
          <div><span>异常</span><b>{{ health.errors.reduce((s: number, e: Row) => s + e.count, 0) }}</b></div>
          <div v-for="k in checked" :key="k"><span>{{ names[k] }} 次数 / 失败</span><b>{{ health.metrics[k].reduce((s: number, e: Row) => s + e.count, 0) }} / {{ fixed(health.metrics[k].reduce((s: number, e: Row) => s + e.failCount, 0)) }}</b></div>
        </div>
        <div class="charts wide">
          <Chart v-for="k in checked" :key="k" :title="`${names[k]} 每分钟次数`" :labels="health.metrics[k].map((m: Row) => m.time.slice(11))" :values="health.metrics[k].map((m: Row) => m.count)" />
        </div>
      </div>
      <div v-if="items.length === 0" class="empty">当前周期还没有应用数据</div>
      <template v-else>
        <Chart v-if="hourly && failing.length" title="每分钟异常数" :labels="labels" :values="total" color="#b42318" :height="160" gap />
        <div v-if="failing.length" class="boards">
          <div v-for="i in failing.slice(0, 24)" :key="i.domain" class="board">
            <div class="panel-head"><router-link :to="to('/problem', i.domain)"><strong>{{ i.domain }}</strong></router-link><span class="fail">{{ i.errors }}</span></div>
            <div v-if="hourly" class="heat"><i v-for="(n, m) in i.minutes" :key="m" :class="level(n)" :title="`${m} 分：${n} 个异常`" /></div>
            <div v-for="d in i.detail" :key="d.name" class="line"><span :title="d.name">{{ d.name }}</span><b>{{ d.count }}</b></div>
            <div v-if="hosts(i).length" class="hosts links">
              <span v-for="[h, n] in hosts(i)" :key="h" class="mono">{{ h }} ×{{ n }}</span>
            </div>
          </div>
        </div>
        <div v-else class="empty">当前周期没有异常</div>
        <h3>全部应用</h3>
        <div class="table-wrap">
          <table>
            <thead><tr><th>应用</th><th>分组</th><th class="num">异常</th><th class="num">Problem</th><template v-if="slow"><th v-for="k in kinds" :key="k" class="num">慢{{ names[k] }}</th></template><th>入口</th></tr></thead>
            <tbody>
              <tr v-for="i in shown" :key="i.domain">
                <td>{{ i.domain }}</td>
                <td>{{ i.group || '-' }}</td>
                <td class="num" :class="{ fail: i.errors > 0 }">{{ i.errors }}</td>
                <td class="num">{{ i.problems }}</td>
                <template v-if="slow"><td v-for="k in kinds" :key="k" class="num">{{ i.long?.[`long-${k}`] || 0 }}</td></template>
                <td class="links">
                  <a v-if="hourly" href="#" @click.prevent="inspect(i.domain)">健康度</a>
                  <router-link v-for="p in ['Transaction', 'Event', 'Problem', 'Heartbeat', 'Cross', 'Business']" :key="p" :to="to(`/${p.toLowerCase()}`, i.domain)">{{ p }}</router-link>
                </td>
              </tr>
            </tbody>
          </table>
        </div>
      </template>
    </template>
  </section>
</template>
