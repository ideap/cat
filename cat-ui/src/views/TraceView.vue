<script setup lang="ts">
import { computed, onMounted, ref } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import { apiGet, errorText, fixed, query } from '../api'
import type { Row } from '../scope'

const colors = ['#3b82c4', '#2f9e6f', '#c27a1e', '#8b5cf6', '#c2477a', '#0e8a9a']
const route = useRoute()
const router = useRouter()
const messageId = ref(String(route.query.messageId || ''))
const trace = ref<{ rootMessageId: string; services: number; truncated: boolean; spans: Row[] } | null>(null)
const error = ref('')
const ms = (us: number) => `${fixed(us / 1000, 1)}ms`

async function load() {
  error.value = ''
  trace.value = null
  if (!messageId.value) return
  await router.replace({ path: '/trace', query: { messageId: messageId.value } })
  try {
    trace.value = await apiGet(query('/api/trace', { messageId: messageId.value }))
  } catch (e) {
    error.value = errorText(e)
  }
}
onMounted(load)

const range = computed(() => {
  const spans = trace.value?.spans || []
  const start = Math.min(...spans.map(s => s.start))
  const end = Math.max(...spans.map(s => s.start + s.durationMicros / 1000))
  return { start, width: Math.max(1, end - start) }
})
const services = computed(() => {
  const out = new Map<string, number>()
  for (const s of trace.value?.spans || []) out.set(s.domain, (out.get(s.domain) || 0) + s.selfMicros)
  return [...out.entries()].map(([domain, self], i) => ({ domain, self, color: colors[i % colors.length] }))
})
const color = (d: string) => services.value.find(s => s.domain === d)?.color
function bar(s: Row) {
  const left = Math.min(99.5, ((s.start - range.value.start) / range.value.width) * 100)
  const width = Math.min(100 - left, (s.durationMicros / 10) / range.value.width)
  return { left: `${left}%`, width: `${Math.max(0.4, width)}%`, background: s.status && s.status !== '0' ? '#d92d20' : color(s.domain) }
}
</script>

<template>
  <section class="card">
    <div class="page-head">
      <div>
        <h2>调用链</h2>
        <p class="muted">从根消息开始，沿 RemoteCall 串起跨进程调用</p>
      </div>
    </div>
    <div class="toolbar">
      <label class="field" style="flex: 1; min-width: 240px;">messageId
        <input v-model="messageId" placeholder="messageId" @keyup.enter="load" />
      </label>
      <button @click="load">查询</button>
    </div>
    <p v-if="error" class="banner error">{{ error }}</p>
    <div v-else-if="!trace" class="empty">输入 messageId 后查询</div>
    <template v-else>
      <p class="meta">
        <span>根消息 <span class="mono">{{ trace.rootMessageId }}</span></span>
        <span>{{ trace.services }} 个服务</span>
        <span>{{ trace.spans.length }} 个 Span</span>
        <span v-if="trace.spans.length">总时长 {{ fixed(range.width, 1) }}ms</span>
        <span v-if="trace.truncated" class="fail">调用链过长，已截断</span>
      </p>
      <p class="meta"><span v-for="s in services" :key="s.domain"><i class="dot" :style="{ background: s.color }" />{{ s.domain }} 自身耗时 {{ ms(s.self) }}</span></p>
      <div v-if="!trace.spans.length" class="empty">这条消息里没有事务</div>
      <div v-else class="table-wrap">
        <table class="report">
          <thead><tr><th>Span</th><th>应用</th><th class="num">耗时</th><th class="num">自身</th><th style="width: 40%">时间线</th><th>Logview</th></tr></thead>
          <tbody>
            <tr v-for="(s, i) in trace.spans" :key="i">
              <td :style="{ paddingLeft: `${12 + s.depth * 16}px` }" :class="{ fail: s.status && s.status !== '0' }">
                <span v-if="s.missing" class="muted">↩ 子消息缺失或已过期</span>
                <template v-else>{{ s.remote ? '↩ ' : '' }}<b>{{ s.type }}</b>:{{ s.name }}</template>
              </td>
              <td :title="s.ip"><i class="dot" :style="{ background: color(s.domain) }" />{{ s.domain }}</td>
              <td class="num">{{ s.missing ? '-' : ms(s.durationMicros) }}</td>
              <td class="num">{{ s.missing ? '-' : ms(s.selfMicros) }}</td>
              <td><div class="timeline"><i :style="bar(s)" /></div></td>
              <td><router-link v-if="!s.missing && (i === 0 || s.remote)" :to="{ path: '/logview', query: { messageId: s.messageId } }">查看</router-link></td>
            </tr>
          </tbody>
        </table>
      </div>
    </template>
  </section>
</template>
