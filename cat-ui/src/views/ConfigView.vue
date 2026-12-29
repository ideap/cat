<script setup lang="ts">
import { onMounted, reactive, ref } from 'vue'
import { apiGet, apiPost, apiPut, errorText } from '../api'
import { can, type Row } from '../scope'

const form = reactive({
  advertiseIp: '',
  sample: 1,
  logviewKeepHours: 24,
  longTransactionMs: 1000,
  tcpPort: 2280,
  httpPort: 8080,
  logviewDir: ''
})
const message = ref('')
const error = ref('')

async function load() {
  error.value = ''
  const data = await apiGet<typeof form>('/api/config')
  Object.assign(form, data)
}

async function save() {
  error.value = ''
  message.value = ''
  try {
    const data = await apiPut<typeof form>('/api/config', form)
    Object.assign(form, data)
    message.value = '已保存'
  } catch (e) {
    error.value = e instanceof Error ? e.message : String(e)
  }
}

onMounted(load)

const ops = ref<Row | null>(null)
const blocked = ref('')
const ignored = ref('')
const groups = ref<{ domain: string; name: string; ips: string }[]>([])
const opsNote = ref({ text: '', ok: true })
const rebuild = reactive({ period: '', reportType: 'day', domain: '' })
const rebuildNote = ref({ text: '', ok: true })
const split = (s: string) => s.split(/[,，\s]+/).filter(Boolean)

function fill(data: Row) {
  data.projects = data.projects.map((p: Row) => ({ ...p, nodeText: p.nodes.join(','), sample: p.sample ?? '' }))
  ops.value = data
  blocked.value = data.blockedDomains.join('\n')
  ignored.value = data.ignoredDomains.join('\n')
  groups.value = Object.entries<Record<string, string[]>>(data.domainGroups).flatMap(([domain, g]) => Object.entries(g).map(([name, ips]) => ({ domain, name, ips: ips.join(',') })))
}

async function act(note: typeof opsNote, action: () => Promise<string>) {
  try {
    note.value = { text: await action(), ok: true }
  } catch (e) {
    note.value = { text: errorText(e), ok: false }
  }
}

onMounted(() => act(opsNote, async () => {
  fill(await apiGet('/api/ops'))
  return ''
}))

function saveOps() {
  const domainGroups: Record<string, Record<string, string[]>> = {}
  for (const g of groups.value.filter(g => g.domain && g.name)) {
    domainGroups[g.domain] = { ...domainGroups[g.domain], [g.name]: split(g.ips) }
  }
  const projects = ops.value!.projects.map(({ nodeText, ...p }: Row) => ({ ...p, nodes: split(nodeText), sample: p.sample === '' ? null : Number(p.sample) }))
  act(opsNote, async () => {
    fill(await apiPut('/api/ops', { ...ops.value, projects, blockedDomains: split(blocked.value), ignoredDomains: split(ignored.value), domainGroups }))
    return '已保存'
  })
}

const addProject = () => ops.value!.projects.push({ domain: '', group: '', owner: '', contact: '', sample: '', nodeText: '' })
const rebuildNow = () => act(rebuildNote, async () => `已重建 ${(await apiPost<{ built: number }>('/api/history/rebuild', { ...rebuild, period: `${rebuild.period}T00:00` })).built} 份报表`)
</script>

<template>
  <section class="card">
    <div class="page-head">
      <div>
        <h2>运行配置</h2>
        <p class="muted">TCP {{ form.tcpPort }} / HTTP {{ form.httpPort }} / Logview {{ form.logviewDir }}</p>
      </div>
    </div>
    <div class="form-grid">
      <label class="field">对外 IP
        <input v-model="form.advertiseIp" />
      </label>
      <label class="field">采样率
        <input v-model.number="form.sample" type="number" step="0.1" min="0" max="1" />
      </label>
      <label class="field">Logview 保留小时
        <input v-model.number="form.logviewKeepHours" type="number" min="1" />
      </label>
      <label class="field">长调用阈值(ms)
        <input v-model.number="form.longTransactionMs" type="number" min="1" />
      </label>
    </div>
    <div class="form-actions">
      <button :disabled="!can('config:runtime:update')" @click="save">保存</button>
    </div>
    <p v-if="message" class="banner ok">{{ message }}</p>
    <p v-if="error" class="banner error">{{ error }}</p>
  </section>
  <section class="card gap">
    <div class="page-head"><div><h2>应用配置</h2><p class="muted">项目信息、按应用采样和路由、消息过滤、机器分组</p></div></div>
    <template v-if="ops">
      <div v-if="ops.projects.length" class="table-wrap">
        <table class="edit">
          <thead><tr><th>应用</th><th>分组</th><th>负责人</th><th>告警联系方式</th><th>采样率</th><th>优先节点</th><th /></tr></thead>
          <tbody>
            <tr v-for="(p, i) in ops.projects" :key="i">
              <td v-for="k in ['domain', 'group', 'owner', 'contact']" :key="k"><input v-model="p[k]" /></td>
              <td><input v-model="p.sample" type="number" step="0.1" min="0" max="1" placeholder="默认" /></td>
              <td><input v-model="p.nodeText" placeholder="逗号分隔" /></td>
              <td><button class="plain" @click="ops.projects.splice(i, 1)">删除</button></td>
            </tr>
          </tbody>
        </table>
      </div>
      <div class="form-actions save"><button class="plain" @click="addProject">新增项目</button></div>
      <h3>机器分组</h3>
      <div v-for="(g, i) in groups" :key="i" class="rule channel gaps">
        <label class="field">应用<input v-model="g.domain" /></label>
        <label class="field">分组名<input v-model="g.name" /></label>
        <label class="field">机器 IP<input v-model="g.ips" placeholder="逗号分隔" /></label>
        <div class="actions"><button class="plain" @click="groups.splice(i, 1)">删除</button></div>
      </div>
      <button class="plain" @click="groups.push({ domain: '', name: '', ips: '' })">新增分组</button>
      <h3>过滤与拓扑</h3>
      <div class="form-grid">
        <label class="field">不接收消息的应用（每行一个）<textarea v-model="blocked" rows="3" /></label>
        <label class="field">不进入全站大盘和统计的应用<textarea v-model="ignored" rows="3" /></label>
        <label class="field">拓扑警告阈值（失败率 %）<input v-model.number="ops.topology.warningPercent" type="number" /></label>
        <label class="field">拓扑错误阈值（失败率 %）<input v-model.number="ops.topology.errorPercent" type="number" /></label>
      </div>
      <div class="form-actions"><button :disabled="!can('config:ops:update')" @click="saveOps">保存应用配置</button></div>
    </template>
    <p v-if="opsNote.text" class="banner note" :class="opsNote.ok ? 'ok' : 'error'">{{ opsNote.text }}</p>
  </section>
  <section class="card gap">
    <div class="page-head"><div><h2>重建历史报表</h2><p class="muted">后台会自动生成已结束周期的报表，需要时可在这里重新计算</p></div></div>
    <div class="toolbar scope">
      <label class="field">周期<select v-model="rebuild.reportType"><option value="day">天</option><option value="week">周</option><option value="month">月</option></select></label>
      <label class="field">所在日期<input v-model="rebuild.period" type="date" /></label>
      <label class="field">应用<input v-model="rebuild.domain" placeholder="全部" /></label>
      <button :disabled="!rebuild.period || !can('report:history:update')" @click="rebuildNow">重建</button>
    </div>
    <p v-if="rebuildNote.text" class="banner" :class="rebuildNote.ok ? 'ok' : 'error'">{{ rebuildNote.text }}</p>
  </section>
</template>
