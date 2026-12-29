<script setup lang="ts">
import { computed, onUnmounted, ref } from 'vue'
import { useRoute } from 'vue-router'
import { apiGet, errorText, fixed, query } from '../api'
import ScopeBar from '../components/ScopeBar.vue'
import DataTable from '../components/DataTable.vue'
import { scope, type Row } from '../scope'

const route = useRoute()
const records = ref<Row[] | null>(null)
const error = ref('')
const level = ref('')
const before = scope.reportType
if (!route.query.reportType) {
  scope.reportType = 'day'
}

onUnmounted(() => {
  if (scope.reportType === 'day') scope.reportType = before
})

async function load(p: Record<string, string>) {
  error.value = ''
  try {
    const q = { ...p, reportType: p.reportType || 'hour' }
    if (p.domain) {
      const s = await apiGet<Row>(query('/api/alerts/summary', q))
      records.value = s.alerts
      related.value = s.related
    } else {
      records.value = await apiGet(query('/api/alerts', q))
      related.value = {}
    }
  } catch (e) {
    error.value = errorText(e)
  }
}
const source = ref('')
const related = ref<Record<string, Row[]>>({})
const titles: Record<string, string> = { errors: '同期异常', failures: '同期失败', dependencies: '同期依赖异常' }
const links: Record<string, string> = { exception: '/problem', system: '/state' }
const page = (s: string) => links[s] || (['transaction', 'event', 'problem', 'business', 'heartbeat', 'dependency', 'storage'].includes(s) ? `/${s}` : '/')
const sources = computed(() => [...new Set((records.value || []).map(r => r.source as string))])
const shown = computed(() => (records.value || []).filter(r => (!level.value || r.level === level.value) && (!source.value || r.source === source.value)))
</script>

<template>
  <section class="card">
    <div class="page-head">
      <div>
        <h2>告警记录</h2>
        <p class="muted">最多显示最近 500 条</p>
      </div>
    </div>
    <ScopeBar global global-label="全部应用" @load="load" @error="e => (error = e)">
      <label class="field">级别
        <select v-model="level"><option value="">全部</option><option value="error">error</option><option value="warning">warning</option><option value="recovered">已恢复</option></select>
      </label>
      <label v-if="sources.length" class="field">来源
        <select v-model="source"><option value="">全部</option><option v-for="s in sources" :key="s" :value="s">{{ s }}</option></select>
      </label>
    </ScopeBar>
    <p v-if="error" class="banner error">{{ error }}</p>
    <div v-else-if="records && !shown.length" class="empty">当前周期没有告警。<router-link to="/alert-rules">配置告警规则</router-link></div>
    <div v-else-if="records" class="table-wrap">
      <table>
        <thead><tr><th>时间</th><th>级别</th><th>应用</th><th>规则</th><th>来源</th><th class="num">取值</th><th>内容</th><th>通知</th></tr></thead>
        <tbody>
          <tr v-for="(r, i) in shown" :key="i">
            <td class="time">{{ r.alertTime.replace('T', ' ') }}</td>
            <td class="time"><span class="dot" :class="r.level" />{{ r.level }}</td>
            <td><router-link :to="{ path: page(r.source), query: { domain: r.domain, period: r.alertTime.slice(0, 13) + ':00', reportType: 'hour' } }">{{ r.domain }}</router-link></td>
            <td>{{ r.ruleName }}</td>
            <td>{{ r.source }}</td>
            <td class="num">{{ fixed(r.alertValue) }}</td>
            <td>{{ r.content }}</td>
            <td>{{ r.delivery || '-' }}</td>
          </tr>
        </tbody>
      </table>
    </div>
    <div v-if="!error" class="charts wide related">
      <div v-for="(rows, g) in related" :key="g">
        <h3>{{ titles[g] || g }}</h3>
        <DataTable :columns="[{ key: 'name', label: '名称' }, g === 'dependencies' ? { key: 'failCount', label: '失败', format: 'int' } : { key: 'count', label: '次数', format: 'int' }]" :rows="rows" logview />
      </div>
    </div>
  </section>
</template>
