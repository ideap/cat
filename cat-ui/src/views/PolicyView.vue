<script setup lang="ts">
import { onMounted, ref } from 'vue'
import { apiGet, apiPut, errorText } from '../api'
import { opts, split, type Field } from '../columns'
import EditTable from '../components/EditTable.vue'
import { can, type Row } from '../scope'

const tabs = ['过滤与阈值', '容量上限', '路由', '业务指标', '展示策略', '拓扑规则']
const tab = ref(tabs[0])
const ops = ref<Row | null>(null)
const flat = ref<Record<string, Row[]>>({})
const note = ref({ text: '', ok: true })

const dom = (hint = '全部'): Field => ({ key: 'domain', label: '应用', hint })
const txt = (key: string, label: string, hint = ''): Field => ({ key, label, hint })
const num = (key: string, label: string, init = 0): Field => ({ key, label, type: 'num', init })
const bool = (key: string, label: string, init = false): Field => ({ key, label, type: 'bool', init })
const list = (key: string, label: string, hint = '逗号分隔'): Field => ({ key, label, type: 'list', hint })
const pick = (key: string, label: string, ...v: string[]): Field => ({ key, label, options: opts(...v) })
const limits = [['maxTypes', '类型数'], ['maxNames', '每类名称数'], ['maxProblems', '问题数'], ['maxMachines', '机器数'], ['maxMetrics', '业务指标数'], ['maxLinks', '调用关系数'], ['maxSeries', '分钟曲线数']]

// 把映射形式的配置摊平成表格行。
type MapSpec = { path: string[]; fields: Field[]; inner: (key: string, value: any) => Row[]; outer?: (rows: Row[]) => any }
const dflt = { ...dom('default 或应用名'), init: 'default' }
const specs: Record<string, MapSpec> = {
  long: { path: ['longThresholds'], fields: [dflt, pick('kind', '类别', 'long-url', 'long-sql', 'long-service', 'long-call', 'long-cache'), num('ms', '下限(ms)', 1000)],
    inner: (domain, v) => Object.entries(v).map(([kind, ms]) => ({ domain, kind, ms })), outer: rows => Object.fromEntries(rows.map(r => [r.kind, r.ms])) },
  tp: { path: ['tpTypes'], fields: [dflt, list('value', '事务类型')], inner: (domain, value) => [{ domain, value }] },
  limits: { path: ['domainLimits'], fields: [dom(''), ...limits.map(([k, l]) => num(k, l))], inner: (domain, v) => [{ ...v, domain }] },
  servers: { path: ['router', 'servers'], fields: [txt('key', '节点'), num('weight', '权重', 1), bool('enabled', '启用', true)], inner: (key, v) => [{ ...v, key }] },
  groups: { path: ['router', 'serverGroups'], fields: [txt('key', '服务器组'), list('value', '节点')], inner: (key, value) => [{ key, value }] },
  boards: { path: ['dashboards'], fields: [txt('key', '看板名'), txt('domain', '应用'), txt('id', '指标')],
    inner: (key, v) => v.map((m: Row) => ({ key, ...m })), outer: rows => rows.map(r => ({ domain: r.domain, id: r.id })) },
  columns: { path: ['topology', 'columns'], fields: [txt('key', '项目分组', '或 default'), num('value', '每行个数', 6)], inner: (key, value) => [{ key, value }] }
}
function holder(spec: MapSpec): [Row, string] {
  const parent = spec.path.length > 1 ? ops.value![spec.path[0]] : ops.value!
  return [parent, spec.path[spec.path.length - 1]]
}

function fill(data: Row) {
  ops.value = data
  days.value = data.baseline.days.join(',')
  weights.value = data.baseline.weights.join(',')
  for (const [id, s] of Object.entries(specs)) {
    const [h, k] = holder(s)
    flat.value[id] = Object.entries(h[k]).flatMap(([key, v]) => s.inner(key, v))
  }
}

function folded(): Row {
  const out: Row = JSON.parse(JSON.stringify(ops.value))
  out.baseline = { days: split(days.value).map(Number), weights: split(weights.value).map(Number) }
  for (const [id, s] of Object.entries(specs)) {
    const by = new Map<string, Row[]>()
    for (const r of flat.value[id]) {
      const key = r[s.fields[0].key]
      if (key) by.set(key, [...(by.get(key) || []), r])
    }
    const map = Object.fromEntries([...by].map(([key, rows]) => {
      const rest = { ...rows[0] }
      delete rest[s.fields[0].key]
      return [key, s.outer ? s.outer(rows) : 'value' in rest ? rest.value : rest]
    }))
    const [h, k] = s.path.length > 1 ? [out[s.path[0]], s.path[1]] : [out, s.path[0]]
    h[k] = map
  }
  return out
}

async function run(action: () => Promise<Row>, done: string) {
  note.value = { text: '', ok: true }
  try {
    fill(await action())
    // 每应用上限的新行沿用当前默认值。
    for (const f of specs.limits.fields.slice(1)) f.init = ops.value!.limits[f.key]
    note.value = { text: done, ok: true }
  } catch (e) {
    note.value = { text: errorText(e), ok: false }
  }
}
onMounted(() => run(() => apiGet('/api/ops'), ''))
const save = () => run(() => apiPut('/api/ops', folded()), '已保存')

const days = ref('')
const weights = ref('')
const storageKinds = ['SQL', 'Cache', 'RPC']
const f = {
  filters: [dom(), txt('type', '事务类型', '如 URL'), txt('name', '名称', '整个类型')],
  policies: [txt('name', '名称'), list('networks', '客户端 IP 前缀', '全部网段'), list('domains', '应用', '全部应用'), txt('serverGroup', '服务器组', '不限'), bool('block', '停止上报')],
  business: [dom(''), txt('id', '指标标识'), txt('title', '标题'), txt('unit', '单位'), num('order', '排序'), { key: 'show', label: '展示', options: { count: '次数', sum: '总和', avg: '平均' } },
    bool('alarm', '允许告警', true), txt('expression', '自定义表达式', '${#应用#,#指标#,#count#} * 100')],
  heartbeat: [txt('metric', '指标', '分组.指标'), txt('title', '标题'), txt('unit', '单位'), num('scale', '除以'), bool('delta', '显示增量'), num('order', '排序'), bool('hidden', '隐藏')],
  storage: [txt('id', '存储 ID'), pick('type', '类别', ...storageKinds), txt('title', '名称'), txt('group', '分组'), txt('link', '链接', 'https://')],
  all: [pick('report', '报表', 'transaction', 'event'), txt('type', '类型'), txt('name', '名称', '全部')],
  rules: [pick('type', '类别', 'RPC', 'SQL', 'Cache'), txt('from', '调用方', '留空为节点规则'), txt('to', '目标', '*'), num('minCount', '最少调用'),
    num('warningFail', '警告失败数'), num('errorFail', '错误失败数'), num('warningMs', '警告耗时(ms)'), num('errorMs', '错误耗时(ms)')]
} satisfies Record<string, Field[]>
</script>

<template>
  <section class="card">
    <div class="page-head">
      <div><h2>报表与路由策略</h2><p class="muted">保存后立即生效，采集类配置只影响之后收到的数据</p></div>
      <button v-if="ops" :disabled="!can('config:ops:update')" @click="save">保存策略</button>
    </div>
    <div class="segmented gaps"><button v-for="t in tabs" :key="t" :class="{ on: tab === t }" @click="tab = t">{{ t }}</button></div>
    <p v-if="note.text" class="banner" :class="note.ok ? 'ok' : 'error'">{{ note.text }}</p>
    <p v-if="!can('config:ops:update')" class="banner warn">当前账号只能查看。</p>
    <template v-if="ops">
      <template v-if="tab === tabs[0]">
        <h3>丢弃的事务</h3>
        <EditTable :rows="ops.filters" :fields="f.filters" />
        <h3>分级慢调用下限</h3>
        <p class="muted">默认 long-url 1000、long-sql 100、long-service 50、long-call 100、long-cache 10 毫秒起，之后按原版分档。</p>
        <EditTable :rows="flat.long" :fields="specs.long.fields" />
        <h3>记录分钟级分位数的事务类型</h3>
        <EditTable :rows="flat.tp" :fields="specs.tp.fields" />
      </template>
      <template v-else-if="tab === tabs[1]">
        <h3>默认上限（每应用每小时）</h3>
        <div class="rule gaps">
          <label v-for="[k, l] in [...limits, ['maxDomains', '跨应用扫描数'], ['maxTraceSpans', '调用链 span 数']]" :key="k" class="field">{{ l }}<input v-model.number="ops.limits[k]" type="number" min="1" /></label>
        </div>
        <h3>按应用覆盖</h3>
        <EditTable :rows="flat.limits" :fields="specs.limits.fields" />
      </template>
      <template v-else-if="tab === tabs[2]">
        <div class="rule gaps">
          <label class="field">客户端聚合前缀<input v-model="ops.router.startTypes" /></label>
          <label class="field">客户端聚合类型<input v-model="ops.router.matchTypes" /></label>
          <label class="field">备用节点<input v-model="ops.router.backup" placeholder="ip:port" /></label>
        </div>
        <h3>节点权重</h3>
        <EditTable :rows="flat.servers" :fields="specs.servers.fields" />
        <h3>服务器组</h3>
        <EditTable :rows="flat.groups" :fields="specs.groups.fields" />
        <h3>路由策略（按顺序匹配第一条）</h3>
        <EditTable :rows="ops.router.policies" :fields="f.policies" />
      </template>
      <template v-else-if="tab === tabs[3]">
        <h3>指标定义</h3>
        <EditTable :rows="ops.business" :fields="f.business" />
        <h3>跨应用看板</h3>
        <EditTable :rows="flat.boards" :fields="specs.boards.fields" />
        <h3>基线</h3>
        <p class="muted">取 N 天前同一分钟数据的加权平均，报表对比曲线和告警共用。</p>
        <div class="form-grid">
          <label class="field">天数<input v-model="days" /></label>
          <label class="field">权重<input v-model="weights" /></label>
        </div>
      </template>
      <template v-else-if="tab === tabs[4]">
        <h3>Heartbeat 展示</h3>
        <EditTable :rows="ops.heartbeatDisplay" :fields="f.heartbeat" />
        <h3>Storage 分组</h3>
        <EditTable :rows="ops.storageGroups" :fields="f.storage" />
        <h3>全站汇总</h3>
        <EditTable :rows="ops.allReport" :fields="f.all" />
      </template>
      <template v-else>
        <h3>节点与边的阈值</h3>
        <p class="muted">只填目标是节点规则；填写调用方（可为 *）是边规则；两者都留空时对该类别全部生效。阈值为 0 表示不判断，没有匹配规则时按全局失败率判断。</p>
        <EditTable :rows="ops.topology.rules" :fields="f.rules" />
        <h3>分组大盘布局</h3>
        <EditTable :rows="flat.columns" :fields="specs.columns.fields" />
      </template>
    </template>
  </section>
</template>
