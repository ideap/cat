<script setup lang="ts">
import { computed, ref } from 'vue'
import { apiGet, errorText, query } from '../api'
import ScopeBar from '../components/ScopeBar.vue'
import TrendPanel from '../components/TrendPanel.vue'
import DataTable from '../components/DataTable.vue'
import { counts, type Column } from '../columns'
import DetailPanel from '../components/DetailPanel.vue'
import { customEnd, customHours, type Row } from '../scope'

const props = defineProps<{ kind: string; title: string }>()
const bar = ref<InstanceType<typeof ScopeBar> | null>(null)
const items = ref<Row[] | null>(null)
const groups = ref<Row[]>([])
const ips = ref<string[]>([])
const ipGroups = ref<string[]>([])
const error = ref('')
const params = ref<Record<string, string>>({})
const ip = ref('')
const keyword = ref('')
const byType = ref('')
const picked = ref<Row | null>(null)
const shown = ref(10)
const version = ref(0)
const extra = ref(false)
const extraFor = ref('')

const isTx = computed(() => props.kind === 'transaction')
const columns = computed<Column[]>(() => [
  ...(byType.value === '*' ? [{ key: 'type', label: 'Type' }] : [{ key: 'type', label: 'Type' }, { key: 'name', label: 'Name' }]),
  ...counts,
  ...(isTx.value
    ? ([
        { key: 'min', label: 'Min(ms)', format: 'int' },
        { key: 'max', label: 'Max(ms)', format: 'int' },
        { key: 'avg', label: 'Avg(ms)', format: 'num' },
        { key: 'line95', label: '95Line(ms)', format: 'int' },
        { key: 'line99', label: '99Line(ms)', format: 'int' },
        ...(extra.value ? extraColumns : [])
      ] as Column[])
    : []),
  { key: 'qps', label: 'QPS', format: 'num' }
])

const extraColumns: Column[] = [
  { key: 'std', label: 'Std', format: 'num' },
  { key: 'line50', label: '50Line', format: 'int' },
  { key: 'line90', label: '90Line', format: 'int' },
  { key: 'line999', label: '99.9Line', format: 'int' },
  { key: 'line9999', label: '99.99Line', format: 'int' }
]
const extraData = ref<Record<string, Row>>({})

async function loadExtra() {
  if (!extra.value || !byType.value) return
  const asked = `${version.value}|${byType.value}`
  try {
    const d = await apiGet<{ columns: Record<string, Row> }>(query('/api/detail', { ...params.value, report: props.kind, ip: ip.value, type: byType.value === '*' ? '' : byType.value }))
    extraData.value = d.columns
    extraFor.value = asked
  } catch (e) {
    error.value = errorText(e)
  }
}

function chooseMachine(m: string) {
  ip.value = m
  bar.value?.load()
}

function seconds(p: Record<string, string>) {
  if (customEnd(p.reportType)) return customHours(p.period, p.reportType) * 3600
  if (!p.reportType) return 3600
  if (p.reportType === 'day') return 86400
  if (p.reportType === 'week') return 7 * 86400
  const [y, m] = p.period.split('-').map(Number)
  return new Date(Date.UTC(y, m, 0)).getUTCDate() * 86400
}

async function load(p: Record<string, string>) {
  error.value = ''
  if (p.domain !== params.value.domain) {
    ip.value = ''
    byType.value = ''
    picked.value = null
  }
  params.value = p
  try {
    if (!p.domain) {
      items.value = []
      return
    }
    const url = `/api/reports/${props.kind}`
    const base = { ...p, ip: ip.value }
    const [report, grouped, ops] = await Promise.all([
      apiGet<{ items: Row[]; ips: string[] }>(query(url, base)),
      props.kind === 'problem' ? Promise.resolve({ items: [] as Row[] }) : apiGet<{ items: Row[] }>(query(url, { ...base, grouped: 'true' })),
      apiGet<{ domainGroups: Record<string, Record<string, string[]>> }>('/api/ops').catch(() => ({ domainGroups: {} as Record<string, Record<string, string[]>> }))
    ])
    const span = seconds(p)
    const withQps = (list: Row[]) => list.map((r): Row => ({ ...r, qps: r.count / span })).sort((a, b) => Number(a.type === 'System') - Number(b.type === 'System') || b.count - a.count)
    items.value = props.kind === 'problem' ? report.items : withQps(report.items)
    groups.value = withQps(grouped.items)
    ips.value = report.ips
    ipGroups.value = Object.keys(ops.domainGroups[p.domain] || {})
    version.value++
    await loadExtra()
  } catch (e) {
    error.value = errorText(e)
  }
}

const rows = computed(() => {
  const list = byType.value === '*' ? groups.value : (items.value || []).filter(r => !byType.value || r.type === byType.value)
  const word = keyword.value.toLowerCase()
  const found = word ? list.filter(r => `${r.status || ''} ${r.type} ${r.name}`.toLowerCase().includes(word)) : list
  return extra.value && extraFor.value === `${version.value}|${byType.value}` ? found.map(r => ({ ...r, ...extraData.value[byType.value === '*' ? r.type : r.name] })) : found
})
const focusType = computed(() => (props.kind === 'problem' ? '' : picked.value?.type || (byType.value !== '*' ? byType.value : '')))
const pickedName = computed(() => (!picked.value ? undefined : props.kind === 'problem' ? `${picked.value.type}:${picked.value.name}` : byType.value === '*' ? '*' : picked.value.name))
</script>

<template>
  <section class="card">
    <div class="page-head">
      <div>
        <h2>{{ title }}</h2>
        <p class="muted">按应用查看小时、天、周、月或自定义范围的报表，点击名称查看趋势和明细</p>
      </div>
      <slot />
    </div>
    <ScopeBar ref="bar" @load="load" @error="e => (error = e)">
      <label class="field">机器
        <select v-model="ip" @change="bar?.load()">
          <option value="">全部</option>
          <option v-for="g in ipGroups" :key="g" :value="`group:${g}`">分组 {{ g }}</option>
          <option v-for="m in ips" :key="m" :value="m">{{ m }}</option>
        </select>
      </label>
      <label v-if="kind !== 'problem'" class="field">类型
        <select v-model="byType" @change="picked = null; loadExtra()">
          <option value="">全部明细</option>
          <option value="*">按类型汇总</option>
          <option v-for="g in groups" :key="g.type" :value="g.type">{{ g.type }}</option>
        </select>
      </label>
      <label class="field">筛选
        <input v-model="keyword" placeholder="类型或名称" />
      </label>
      <label v-if="isTx && byType" class="check"><input v-model="extra" type="checkbox" @change="loadExtra" /> 更多分位数</label>
    </ScopeBar>
    <p v-if="error" class="banner error">{{ error }}</p>
    <div v-else-if="items && items.length === 0" class="empty">当前条件下没有{{ title }}数据</div>
    <template v-else-if="items">
      <div class="trend-holder">
        <button v-if="picked" class="plain close" @click="picked = null">看全部趋势</button>
        <TrendPanel
          :key="version" :report="kind" :domain="params.domain" :ip="ip" :failures="kind !== 'problem'" :duration="isTx"
          :type="picked ? (kind === 'problem' ? picked.status : picked.type) : byType && byType !== '*' ? byType : undefined"
          :name="pickedName"
          :title="picked ? `${kind === 'problem' ? picked.status : picked.type} / ${picked.name}` : `总体趋势 ${byType !== '*' ? byType : ''}`"
        />
      </div>
      <DetailPanel v-if="focusType" :key="`${version}|${focusType}|${picked?.name || ''}`" :report="kind" :params="params" :type="focusType" :name="picked && byType !== '*' ? picked.name : ''" :ip="ip" @machine="chooseMachine" />
      <DataTable v-if="kind !== 'problem'" :columns="columns" :rows="rows" logview pickable @pick="r => (picked = r)" />
      <div v-else class="table-wrap">
        <table class="report">
          <thead><tr><th>Status</th><th>Type</th><th>Name</th><th class="num">Count</th><th>Logview</th></tr></thead>
          <tbody>
            <tr v-for="(item, index) in rows" :key="index">
              <td>{{ item.status }}</td>
              <td>{{ item.type }}</td>
              <td><a href="#" @click.prevent="picked = item">{{ item.name }}</a></td>
              <td class="num">{{ item.count }}</td>
              <td class="links">
                <router-link v-for="id in (item.messageIds || []).slice(0, shown)" :key="id" class="chip mono" :title="id" :to="{ path: '/logview', query: { messageId: id } }">{{ id.split('-').slice(-1)[0] }}</router-link>
                <a v-if="(item.messageIds || []).length > shown" href="#" @click.prevent="shown = 100">+{{ item.messageIds.length - shown }}</a>
              </td>
            </tr>
          </tbody>
        </table>
      </div>
    </template>
  </section>
</template>
