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
    <div class="page-head">
      <div>
        <h2>概览</h2>
        <p class="muted">当前小时的接入量和应用列表</p>
      </div>
    </div>
    <div class="toolbar">
      <label class="field">小时
        <input v-model="period" />
      </label>
      <button @click="load">刷新</button>
    </div>
    <p v-if="error" class="banner error">{{ error }}</p>
    <div v-if="overview" class="stats">
      <div class="stat"><span>已接收</span><strong>{{ overview.received }}</strong></div>
      <div class="stat"><span>丢失</span><strong>{{ overview.lost }}</strong></div>
      <div class="stat"><span>小时</span><strong>{{ overview.period }}</strong></div>
    </div>
    <div v-if="overview && overview.domains.length === 0" class="empty">这一小时还没有应用数据</div>
    <div v-else-if="overview" class="table-wrap">
      <table>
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
    </div>
  </section>
</template>
