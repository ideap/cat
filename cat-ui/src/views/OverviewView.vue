<script setup lang="ts">
import { onMounted, ref } from 'vue'
import { apiGet, hourQuery } from '../api'

interface Overview {
  period: string
  domains: string[]
  received: number
  lost: number
}

const overview = ref<Overview | null>(null)
const error = ref('')
const period = ref('')

async function load() {
  error.value = ''
  try {
    const query = hourQuery(period.value)
    overview.value = await apiGet<Overview>(query ? `/api/overview?${query}` : '/api/overview')
    period.value = overview.value.period.length === 16 ? `${overview.value.period}:00` : overview.value.period
  } catch (e) {
    error.value = e instanceof Error ? e.message : String(e)
  }
}

onMounted(load)
</script>

<template>
  <section class="card">
    <h2>概览</h2>
    <div class="toolbar">
      <input v-model="period" />
      <button @click="load">刷新</button>
    </div>
    <p v-if="error" class="error">{{ error }}</p>
    <p v-if="overview" class="muted">已接收 {{ overview.received }} 条，丢失 {{ overview.lost }} 条，小时 {{ overview.period }}</p>
    <table v-if="overview">
      <thead><tr><th>应用</th><th>入口</th></tr></thead>
      <tbody>
        <tr v-for="domain in overview.domains" :key="domain">
          <td>{{ domain }}</td>
          <td>
            <router-link :to="`/transaction?domain=${domain}`">Transaction</router-link>
            ·
            <router-link :to="`/logview`">Logview</router-link>
          </td>
        </tr>
      </tbody>
    </table>
  </section>
</template>
