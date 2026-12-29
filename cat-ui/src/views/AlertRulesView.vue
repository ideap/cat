<script setup lang="ts">
import { onMounted, ref } from 'vue'
import { apiGet, apiPost, apiPut, errorText } from '../api'
import type { Row } from '../scope'

const sources: Record<string, [string, string, string]> = {
  transaction: ['Transaction', 'Type', 'Name'],
  event: ['Event', 'Type', 'Name'],
  problem: ['Problem', 'Status，如 Exception', '异常名'],
  business: ['Business', '标签，如 k=v', '指标名'],
  heartbeat: ['Heartbeat', '机器 IP', '分组.指标，如 system.load.average'],
  dependency: ['Dependency', 'RPC / SQL / Cache', '被依赖方']
}
const metrics = { count: '次数', fail: '失败数', failPercent: '失败率(%)', avg: '平均值', sum: '总和' }
const conditions = { max: '每分钟大于', min: '每分钟小于', sum: '合计大于', sumMin: '合计小于', rise: '高于基线(%)', drop: '低于基线(%)', fluctuateUp: '环比上涨(%)', fluctuateDown: '环比下跌(%)' }
const formats = { json: 'JSON', wecom: '企业微信', dingtalk: '钉钉', feishu: '飞书', custom: '自定义（邮件/短信网关）' }
const PLACEHOLDERS = '${title} ${content} ${receiver} ${domain} ${type}'

const config = ref<{ rules: Row[]; channels: Row[] } | null>(null)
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
const addRule = () => config.value!.rules.push({ name: '', enabled: true, source: 'transaction', domain: '*', type: 'URL', target: '*', metric: 'failPercent', condition: 'max', threshold: 5, minutes: 3, level: 'warning', cooldownMinutes: 10 })
const addChannel = () => config.value!.channels.push({ name: '', enabled: true, url: '', format: 'json', template: '', receiver: '' })
</script>

<template>
  <section class="card">
    <div class="page-head">
      <div>
        <h2>告警规则</h2>
        <p class="muted">每分钟检查已结束的分钟。应用、类型、名称填 * 表示全部；Heartbeat 固定比较指标值</p>
      </div>
    </div>
    <p v-if="message" class="banner ok">{{ message }}</p>
    <p v-if="error" class="banner error">{{ error }}</p>
    <template v-if="config">
      <div v-if="!config.rules.length" class="empty">还没有告警规则</div>
      <div v-for="(r, i) in config.rules" :key="i" class="panel">
        <div class="rule">
          <label class="field">规则名<input v-model="r.name" /></label>
          <label class="field">来源<select v-model="r.source"><option v-for="(s, k) in sources" :key="k" :value="k">{{ s[0] }}</option></select></label>
          <label class="field">应用<input v-model="r.domain" /></label>
          <label class="field">{{ sources[r.source]?.[1] }}<input v-model="r.type" /></label>
          <label class="field">{{ sources[r.source]?.[2] }}<input v-model="r.target" /></label>
          <label class="field">级别<select v-model="r.level"><option value="warning">warning</option><option value="error">error</option></select></label>
          <label class="field">指标<select v-model="r.metric" :disabled="r.source === 'heartbeat'"><option v-for="(m, k) in metrics" :key="k" :value="k">{{ r.source === 'heartbeat' ? '指标值' : m }}</option></select></label>
          <label class="field">条件<select v-model="r.condition"><option v-for="(c, k) in conditions" :key="k" :value="k">{{ c }}</option></select></label>
          <label class="field">阈值<input v-model.number="r.threshold" type="number" step="any" /></label>
          <label class="field">窗口(分钟)<input v-model.number="r.minutes" type="number" min="1" max="60" /></label>
          <label class="field">静默(分钟)<input v-model.number="r.cooldownMinutes" type="number" min="0" max="1440" /></label>
          <div class="actions"><label><input v-model="r.enabled" type="checkbox" /> 启用</label><button class="plain" @click="config.rules.splice(i, 1)">删除</button></div>
        </div>
      </div>
      <button class="plain" @click="addRule">新增规则</button>

      <h3>通知通道</h3>
      <p class="muted">告警会推送到所有启用的通道。接收人为空时使用配置页里该应用的联系方式。自定义模板可用 {{ PLACEHOLDERS }}，非 JSON 模板按表单提交。</p>
      <div v-if="!config.channels.length" class="empty">没有通知通道，告警只记录不推送</div>
      <div v-for="(c, i) in config.channels" :key="i" class="panel">
        <div class="rule channel">
          <label class="field">通道名<input v-model="c.name" /></label>
          <label class="field">格式<select v-model="c.format"><option v-for="(f, k) in formats" :key="k" :value="k">{{ f }}</option></select></label>
          <label class="field">Webhook 地址<input v-model="c.url" placeholder="https://" /></label>
          <label class="field">接收人<input v-model="c.receiver" /></label>
          <div class="actions"><label><input v-model="c.enabled" type="checkbox" /> 启用</label><button class="plain" @click="test(c)">测试</button><button class="plain" @click="config.channels.splice(i, 1)">删除</button></div>
        </div>
        <label v-if="c.format === 'custom'" class="field template">请求体模板<textarea v-model="c.template" rows="3" placeholder='{"to":"${receiver}","title":"${title}","body":"${content}"}' /></label>
      </div>
      <button class="plain" @click="addChannel">新增通道</button>
      <div class="form-actions save"><button @click="save">保存全部</button></div>
    </template>
  </section>
</template>
