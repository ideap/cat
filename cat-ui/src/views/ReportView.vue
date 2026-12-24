<script setup lang="ts">
import { computed, onMounted, ref, watch } from 'vue'
import { useRoute } from 'vue-router'
import { apiGet, hourQuery } from '../api'

const props = defineProps<{ kind: string; title: string }>()
const route = useRoute()
const domain = ref(String(route.query.domain || ''))
const period = ref('')
const domains = ref<string[]>([])
const report = ref<Record<string, unknown> | null>(null)
const error = ref('')

const items = computed(() => ((report.value?.items as Record<string, unknown>[]) || []))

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
    <div class="page-head">
      <div>
        <h2>{{ title }}</h2>
        <p class="muted">按应用和小时查询</p>
      </div>
    </div>
    <div class="toolbar">
      <label class="field">应用
        <select v-model="domain">
          <option v-for="item in domains" :key="item" :value="item">{{ item }}</option>
        </select>
      </label>
      <label class="field">小时
        <input v-model="period" />
      </label>
      <button @click="load">查询</button>
    </div>
    <p v-if="error" class="banner error">{{ error }}</p>
    <div v-else-if="report && items.length === 0" class="empty">当前条件下没有{{ title }}数据</div>
    <div v-else-if="kind === 'transaction' || kind === 'event'" class="table-wrap">
      <table class="report">
        <thead>
          <tr>
            <th>Type</th><th>Name</th><th class="num">Count</th><th class="num">Fail</th><th v-if="kind === 'transaction'" class="num">Avg(ms)</th><th>Logview</th>
          </tr>
        </thead>
        <tbody>
          <tr v-for="(item, index) in items" :key="index">
            <td>{{ item.type }}</td>
            <td>{{ item.name }}</td>
            <td class="num">{{ item.count }}</td>
            <td class="num" :class="{ fail: Number(item.failCount) > 0 }">{{ item.failCount }}</td>
            <td v-if="kind === 'transaction'" class="num">{{ item.avg }}</td>
            <td class="mono"><router-link v-if="item.sampleMessageId" :to="`/logview?messageId=${item.sampleMessageId}`">{{ item.sampleMessageId }}</router-link></td>
          </tr>
        </tbody>
      </table>
    </div>
    <div v-else-if="kind === 'problem'" class="table-wrap">
      <table class="report">
        <thead><tr><th>Status</th><th>Type</th><th>Name</th><th class="num">Count</th><th>Logview</th></tr></thead>
        <tbody>
          <tr v-for="(item, index) in items" :key="index">
            <td>{{ item.status }}</td>
            <td>{{ item.type }}</td>
            <td>{{ item.name }}</td>
            <td class="num">{{ item.count }}</td>
            <td class="mono">
              <router-link v-for="id in (item.messageIds as string[] || [])" :key="id" :to="`/logview?messageId=${id}`">{{ id }} </router-link>
            </td>
          </tr>
        </tbody>
      </table>
    </div>
    <div v-else class="table-wrap">
      <table class="report">
        <thead><tr><th>IP</th><th>Type</th><th>Name</th><th>Time</th><th>Data</th></tr></thead>
        <tbody>
          <tr v-for="(item, index) in items" :key="index">
            <td class="mono">{{ item.ip }}</td>
            <td>{{ item.type }}</td>
            <td>{{ item.name }}</td>
            <td class="time">{{ formatTime(Number(item.timestamp) || 0) }}</td>
            <td><pre>{{ item.data }}</pre></td>
          </tr>
        </tbody>
      </table>
    </div>
  </section>
</template>
