<script setup lang="ts">
import { onMounted, ref } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import { apiGet } from '../api'

interface Node {
  kind: string
  type: string
  name: string
  status: string
  data: string
  durationMicros: number
  children?: Node[]
}

interface Row {
  depth: number
  kind: string
  type: string
  name: string
  status: string
  data: string
  duration: string
}

const route = useRoute()
const router = useRouter()
const messageId = ref(String(route.query.messageId || ''))
const tree = ref<Record<string, unknown> | null>(null)
const error = ref('')

async function load() {
  error.value = ''
  tree.value = null
  if (!messageId.value) {
    return
  }
  await router.replace({ path: '/logview', query: { messageId: messageId.value } })
  try {
    tree.value = await apiGet<Record<string, unknown>>(`/api/logview?messageId=${encodeURIComponent(messageId.value)}`)
  } catch (e) {
    error.value = e instanceof Error ? e.message : String(e)
  }
}

function rows(node: Node | undefined, depth = 0): Row[] {
  if (!node) {
    return []
  }
  const current: Row = {
    depth,
    kind: node.kind,
    type: node.type,
    name: node.name,
    status: node.status || '',
    data: node.data || '',
    duration: node.durationMicros ? `${Math.round(node.durationMicros / 1000)}ms` : ''
  }
  return [current, ...(node.children || []).flatMap(child => rows(child, depth + 1))]
}

onMounted(load)
</script>

<template>
  <section class="card">
    <div class="page-head">
      <div>
        <h2>Logview</h2>
        <p class="muted">按 messageId 回看消息树</p>
      </div>
    </div>
    <div class="toolbar">
      <label class="field" style="flex: 1; min-width: 240px;">messageId
        <input v-model="messageId" placeholder="messageId" />
      </label>
      <button @click="load">查询</button>
    </div>
    <p v-if="error" class="banner error">{{ error }}</p>
    <div v-else-if="!messageId" class="empty">输入 messageId 后查询</div>
    <div v-else-if="tree">
      <p class="meta">
        <span>{{ tree.domain }}</span>
        <span>{{ tree.ip }}</span>
        <span class="mono">{{ tree.messageId }}</span>
      </p>
      <div class="tree">
        <div v-for="(row, index) in rows(tree.message as Node)" :key="index" class="tree-row">
          <div class="tree-name" :style="{ paddingLeft: `${row.depth * 16}px` }">
            <span class="kind" :class="row.kind">{{ row.kind }}</span>{{ row.type }}:{{ row.name }}
          </div>
          <div class="tree-status" :class="{ bad: row.status && row.status !== '0' }" :title="row.status || '-'">{{ row.status || '-' }}</div>
          <div class="tree-duration">{{ row.duration || '-' }}</div>
          <div class="tree-data">{{ row.data }}</div>
        </div>
      </div>
    </div>
  </section>
</template>
