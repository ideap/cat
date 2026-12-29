<script setup lang="ts">
import { computed, onUnmounted, ref } from 'vue'
import { useRoute } from 'vue-router'
import { apiGet, errorText, fixed, query } from '../api'
import ScopeBar from '../components/ScopeBar.vue'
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
    records.value = await apiGet(query('/api/alerts', { ...p, reportType: p.reportType || 'hour' }))
  } catch (e) {
    error.value = errorText(e)
  }
}
const shown = computed(() => (records.value || []).filter(r => !level.value || r.level === level.value))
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
        <select v-model="level"><option value="">全部</option><option value="error">error</option><option value="warning">warning</option></select>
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
            <td><router-link :to="{ path: `/${r.source}`, query: { domain: r.domain, period: r.alertTime.slice(0, 13) + ':00', reportType: 'hour' } }">{{ r.domain }}</router-link></td>
            <td>{{ r.ruleName }}</td>
            <td>{{ r.source }}</td>
            <td class="num">{{ fixed(r.alertValue) }}</td>
            <td>{{ r.content }}</td>
            <td>{{ r.delivery || '-' }}</td>
          </tr>
        </tbody>
      </table>
    </div>
  </section>
</template>
