<script setup lang="ts">
import { onMounted, ref, watch } from 'vue'
import { useRoute } from 'vue-router'
import { apiGet, hourQuery } from '../api'

const props = defineProps<{ kind: string; title: string }>()
const route = useRoute()
const domain = ref(String(route.query.domain || ''))
const period = ref('')
const domains = ref<string[]>([])
const report = ref<Record<string, unknown> | null>(null)
const error = ref('')

async function loadDomains() {
  const query = hourQuery(period.value)
  const overview = await apiGet<{ period: string; domains: string[] }>(query ? `/api/overview?${query}` : '/api/overview')
  period.value = overview.period.length === 16 ? `${overview.period}:00` : overview.period
  domains.value = overview.domains
  if (!domain.value && domains.value.length > 0) {
    domain.value = domains.value[0]
  }
}

async function load() {
  error.value = ''
  try {
    await loadDomains()
    if (!domain.value) {
      report.value = { items: [] }
      return
    }
    report.value = await apiGet<Record<string, unknown>>(`/api/reports/${props.kind}?domain=${encodeURIComponent(domain.value)}&${hourQuery(period.value)}`)
  } catch (e) {
    error.value = e instanceof Error ? e.message : String(e)
  }
}

function formatTime(value: number) {
  if (!value) {
    return ''
  }
  return new Date(value).toLocaleString()
}

onMounted(load)
watch(() => props.kind, load)
</script>

<template>
  <section class="card">
    <h2>{{ title }}</h2>
    <div class="toolbar">
      <select v-model="domain">
        <option v-for="item in domains" :key="item" :value="item">{{ item }}</option>
      </select>
      <input v-model="period" />
      <button @click="load">查询</button>
    </div>
    <p v-if="error" class="error">{{ error }}</p>
    <table v-if="kind === 'transaction' || kind === 'event'">
      <thead>
        <tr>
          <th>Type</th><th>Name</th><th>Count</th><th>Fail</th><th v-if="kind === 'transaction'">Avg(ms)</th><th>Logview</th>
        </tr>
      </thead>
      <tbody>
        <tr v-for="(item, index) in ((report?.items as any[]) || [])" :key="index">
          <td>{{ item.type }}</td>
          <td>{{ item.name }}</td>
          <td>{{ item.count }}</td>
          <td>{{ item.failCount }}</td>
          <td v-if="kind === 'transaction'">{{ item.avg }}</td>
          <td><router-link v-if="item.sampleMessageId" :to="`/logview?messageId=${item.sampleMessageId}`">{{ item.sampleMessageId }}</router-link></td>
        </tr>
      </tbody>
    </table>
    <table v-else-if="kind === 'problem'">
      <thead><tr><th>Status</th><th>Type</th><th>Name</th><th>Count</th><th>Logview</th></tr></thead>
      <tbody>
        <tr v-for="(item, index) in ((report?.items as any[]) || [])" :key="index">
          <td>{{ item.status }}</td>
          <td>{{ item.type }}</td>
          <td>{{ item.name }}</td>
          <td>{{ item.count }}</td>
          <td>
            <router-link v-for="id in item.messageIds || []" :key="id" :to="`/logview?messageId=${id}`">{{ id }} </router-link>
          </td>
        </tr>
      </tbody>
    </table>
    <table v-else>
      <thead><tr><th>IP</th><th>Type</th><th>Name</th><th>Time</th><th>Data</th></tr></thead>
      <tbody>
        <tr v-for="(item, index) in ((report?.items as any[]) || [])" :key="index">
          <td>{{ item.ip }}</td>
          <td>{{ item.type }}</td>
          <td>{{ item.name }}</td>
          <td>{{ formatTime(item.timestamp) }}</td>
          <td><pre>{{ item.data }}</pre></td>
        </tr>
      </tbody>
    </table>
  </section>
</template>
