<script setup lang="ts">
import { onMounted, ref } from 'vue'
import { apiGet, apiPost, apiPut, errorText } from '../api'
import { opts, type Field } from '../columns'
import EditTable from '../components/EditTable.vue'
import { can, type Row } from '../scope'

const sources: Record<string, [string, string, string]> = {
  transaction: ['Transaction', 'Type', 'Name'],
  event: ['Event', 'Type', 'Name'],
  problem: ['Problem', 'Exception / long-sql 等', '名称'],
  business: ['Business', '标签，如 k=v', '指标名'],
  heartbeat: ['Heartbeat', '机器 IP', '分组.指标，如 system.load.average'],
  dependency: ['Dependency', 'RPC / SQL / Cache', '被依赖方'],
  storage: ['Storage', 'SQL / Cache / RPC', '存储;机器;操作'],
  system: ['自身监控', '节点标识', 'node / delay / dumpLoss / offline']
}
const metrics = { count: '次数', fail: '失败数', failPercent: '失败率(%)', avg: '平均值', sum: '总和' }
const conditions = { max: '每分钟大于', min: '每分钟小于', sum: '合计大于', sumMin: '合计小于', rise: '高于基线(%)', drop: '低于基线(%)', riseVal: '高于基线(差值)', dropVal: '低于基线(差值)', fluctuateUp: '环比上涨(%)', fluctuateDown: '环比下跌(%)', expr: '自定义表达式' }
const formats = { json: 'JSON', wecom: '企业微信', dingtalk: '钉钉', feishu: '飞书', custom: '自定义（邮件/短信网关）', smtp: 'SMTP 邮件' }
const PLACEHOLDERS = '${title} ${content} ${receiver} ${domain} ${type} ${time}'
const levels = opts('warning', 'error')
const subs: Field[] = [
  { key: 'metric', label: '指标', options: { '': '同主条件', ...metrics } }, { key: 'condition', label: '条件', options: conditions },
  { key: 'threshold', label: '阈值', type: 'num' }, { key: 'minutes', label: '窗口(0 同主条件)', type: 'num' }, { key: 'expression', label: '表达式', hint: 'last > base * 2' }
]
const from: Field = { key: 'source', label: '来源', options: { '*': '全部', ...Object.fromEntries(Object.entries(sources).map(([k, v]) => [k, v[0]])), exception: '异常阈值' } }
const policyFields: Field[] = [from, { key: 'domain', label: '应用', hint: '全部' }, { key: 'level', label: '级别', options: { '*': '全部', ...levels } },
  { key: 'channels', label: '通道', type: 'list', hint: '全部通道' }, { key: 'suspendMinutes', label: '静默(分钟)', type: 'opt', hint: '按规则' }, { key: 'recoverMinutes', label: '恢复(分钟)', type: 'opt', hint: '按规则' }]
const receiverFields: Field[] = [from, { key: 'domain', label: '应用', hint: '默认接收人' }, { key: 'email', label: '邮箱' }, { key: 'phone', label: '手机' }, { key: 'im', label: 'IM 账号' }, { key: 'enabled', label: '启用', type: 'bool', init: true }]
const exceptionFields: Field[] = [{ key: 'domain', label: '应用', init: 'default' }, { key: 'name', label: '异常名或 Total', init: 'Total' }, { key: 'warning', label: 'Warning(次/分)', type: 'num' }, { key: 'error', label: 'Error(次/分)', type: 'num' }]
const excludeFields: Field[] = [{ key: 'domain', label: '应用', init: 'default' }, { key: 'name', label: '异常名' }]

const config = ref<Row | null>(null)
const error = ref('')
const message = ref('')

async function run(action: () => Promise<unknown>, done = '') {
  error.value = ''
  message.value = ''
  try {
    await action()
    message.value = done
  } catch (e) {
    error.value = errorText(e)
  }
}

onMounted(() => run(async () => (config.value = await apiGet('/api/alerts/config'))))
const save = () => run(async () => (config.value = await apiPut('/api/alerts/config', config.value)), '已保存')
const test = (c: Row) => run(() => apiPost('/api/alerts/test', c), `通道「${c.name}」发送成功`)
const addRule = () => config.value!.rules.push({ name: '', enabled: true, source: 'transaction', domain: '*', type: 'URL', target: '*', metric: 'failPercent', condition: 'max', threshold: 5, minutes: 3, level: 'warning', cooldownMinutes: 10, expression: '', start: '', end: '', and: [], or: [], group: '', priority: 0, channels: [], recoverMinutes: 0, delta: false })
const addChannel = () => config.value!.channels.push({ name: '', enabled: true, url: '', format: 'json', template: '', receiver: '', contact: '', method: 'POST', successCode: '', batch: true })
const changeSource = (r: Row) => {
  if (r.source === 'system') Object.assign(r, { type: '*', target: 'node', metric: 'fail' })
}
const toggle = (r: Row, name: string) => (r.channels = r.channels.includes(name) ? r.channels.filter((c: string) => c !== name) : [...r.channels, name])
</script>

<template>
  <section class="card">
    <div class="page-head">
      <div>
        <h2>告警规则</h2>
        <p class="muted">每分钟检查已结束的分钟。应用、类型、名称填 * 表示全部；Heartbeat 固定比较指标值</p>
      </div>
      <label v-if="config"><input v-model="config.paused" type="checkbox" /> 全局暂停发送</label>
    </div>
    <p v-if="message" class="banner ok">{{ message }}</p>
    <p v-if="error" class="banner error">{{ error }}</p>
    <template v-if="config">
      <div v-if="!config.rules.length" class="empty">还没有告警规则</div>
      <div v-for="(r, i) in config.rules" :key="i" class="panel">
        <div class="rule">
          <label class="field">规则名<input v-model="r.name" /></label>
          <label class="field">来源<select v-model="r.source" @change="changeSource(r)"><option v-for="(s, k) in sources" :key="k" :value="k">{{ s[0] }}</option></select></label>
          <label class="field">应用<input v-model="r.domain" :disabled="r.source === 'system'" /></label>
          <label class="field">{{ sources[r.source]?.[1] }}<input v-model="r.type" /></label>
          <label class="field">{{ sources[r.source]?.[2] }}<input v-model="r.target" /></label>
          <label class="field">级别<select v-model="r.level"><option value="warning">warning</option><option value="error">error</option></select></label>
          <label class="field">指标<select v-model="r.metric" :disabled="r.source === 'heartbeat'"><option v-for="(m, k) in metrics" :key="k" :value="k">{{ r.source === 'heartbeat' ? '指标值' : m }}</option></select></label>
          <label class="field">条件<select v-model="r.condition"><option v-for="(c, k) in conditions" :key="k" :value="k">{{ c }}</option></select></label>
          <label v-if="r.condition === 'expr'" class="field">表达式<input v-model="r.expression" placeholder="last > base * 2 && last > 10" /></label>
          <label v-else class="field">阈值<input v-model.number="r.threshold" type="number" step="any" /></label>
          <label class="field">窗口(分钟)<input v-model.number="r.minutes" type="number" min="1" max="60" /></label>
          <label class="field">静默(分钟)<input v-model.number="r.cooldownMinutes" type="number" min="0" max="1440" /></label>
          <div class="actions"><label><input v-model="r.enabled" type="checkbox" /> 启用</label><button class="plain" @click="config.rules.splice(i, 1)">删除</button></div>
        </div>
        <p v-if="r.source === 'system'" class="muted">node 的失败数是丢失消息、总和是字节数；delay 取平均值（毫秒）；dumpLoss、offline 取次数。</p>
        <details class="raw more">
          <summary>高级设置<template v-if="r.start || r.and.length || r.or.length || r.group || r.recoverMinutes || r.channels.length">（已设置）</template></summary>
          <div class="rule">
            <label class="field">生效开始<input v-model="r.start" placeholder="00:00" /></label>
            <label class="field">生效结束<input v-model="r.end" placeholder="24:00" /></label>
            <label class="field">恢复通知(分钟)<input v-model.number="r.recoverMinutes" type="number" min="0" max="1440" /></label>
            <label class="field">规则组<input v-model="r.group" /></label>
            <label class="field">组内优先级<input v-model.number="r.priority" type="number" /></label>
            <label v-if="r.source === 'heartbeat'" class="check"><input v-model="r.delta" type="checkbox" /> 按增量判断</label>
          </div>
          <p v-if="config.channels.length" class="actions">指定通道（不选则按策略）<label v-for="c in config.channels.filter((x: Row) => x.name)" :key="c.name"><input type="checkbox" :checked="r.channels.includes(c.name)" @change="toggle(r, c.name)" /> {{ c.name }}</label></p>
          <h4>附加条件（同时满足）</h4>
          <EditTable :rows="r.and" :fields="subs" add="新增附加条件" />
          <h4>其他级别的条件（命中时取最高级别）</h4>
          <div v-for="(o, j) in r.or" :key="j" class="alt">
            <div class="actions"><select v-model="o.level"><option v-for="l in levels" :key="l">{{ l }}</option></select><a href="#" @click.prevent="r.or.splice(j, 1)">移除</a></div>
            <EditTable :rows="o.all" :fields="subs" add="新增条件" />
          </div>
          <button class="plain" @click="r.or.push({ level: 'error', all: [{ metric: '', condition: 'max', threshold: 0, minutes: 0, expression: '' }] })">新增备选级别</button>
        </details>
      </div>
      <button class="plain" @click="addRule">新增规则</button>

      <h3>异常阈值</h3>
      <p class="muted">每分钟异常数达到阈值时告警。应用填 default 作为兜底，同名的应用配置优先。</p>
      <EditTable :rows="config.exceptions" :fields="exceptionFields" add="新增异常阈值" />
      <h3>排除的异常</h3>
      <EditTable :rows="config.excludes" :fields="excludeFields" add="新增排除项" />

      <h3>通知通道</h3>
      <p class="muted">没有指定通道或匹配策略时发给所有启用的通道。选择接收人类型后合并下方的默认接收人和应用接收人，否则接收人为空时使用该应用的联系方式。SMTP 服务器由环境变量 CAT_SMTP_* 配置。自定义模板可用 {{ PLACEHOLDERS }}，非 JSON 模板按表单提交。</p>
      <div v-if="!config.channels.length" class="empty">没有通知通道，告警只记录不推送</div>
      <div v-for="(c, i) in config.channels" :key="i" class="panel">
        <div class="rule channel">
          <label class="field">通道名<input v-model="c.name" /></label>
          <label class="field">格式<select v-model="c.format"><option v-for="(f, k) in formats" :key="k" :value="k">{{ f }}</option></select></label>
          <label class="field">Webhook 地址<input v-model="c.url" :disabled="c.format === 'smtp'" :placeholder="c.format === 'smtp' ? '使用 CAT_SMTP_HOST' : 'https://'" /></label>
          <label class="field">接收人<input v-model="c.receiver" /></label>
          <div class="actions"><label><input v-model="c.enabled" type="checkbox" /> 启用</label><button class="plain" @click="test(c)">测试</button><button class="plain" @click="config.channels.splice(i, 1)">删除</button></div>
        </div>
        <div class="rule template">
          <label v-if="c.format !== 'smtp'" class="field">接收人类型<select v-model="c.contact"><option value="">仅通道接收人</option><option value="email">邮箱</option><option value="phone">手机</option><option value="im">IM</option></select></label>
          <label v-if="c.format !== 'smtp'" class="field">请求方法<select v-model="c.method"><option>POST</option><option>GET</option></select></label>
          <label v-if="c.format !== 'smtp'" class="field">成功标识<input v-model="c.successCode" placeholder="响应需包含" /></label>
          <label class="check"><input v-model="c.batch" type="checkbox" /> 多人合并发送</label>
        </div>
        <label v-if="c.format === 'custom'" class="field template">请求体模板<textarea v-model="c.template" rows="3" placeholder='{"to":"${receiver}","title":"${title}","body":"${content}"}' /></label>
      </div>
      <button class="plain" @click="addChannel">新增通道</button>
      <h3>接收人</h3>
      <EditTable :rows="config.receivers" :fields="receiverFields" add="新增接收人" />
      <h3>分发策略</h3>
      <EditTable :rows="config.policies" :fields="policyFields" add="新增策略" />
      <div class="form-actions save"><button :disabled="!can('alert:rule:update')" @click="save">保存全部</button><span v-if="message" class="muted">{{ message }}</span><span v-if="error" class="fail">{{ error }}</span></div>
    </template>
  </section>
</template>
