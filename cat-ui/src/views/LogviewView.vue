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

function lines(node: Node | undefined, depth = 0): string[] {
  if (!node) {
    return []
  }
  const pad = '  '.repeat(depth)
  const duration = node.durationMicros ? ` ${Math.round(node.durationMicros / 1000)}ms` : ''
  const current = `${pad}${node.kind} ${node.type}:${node.name} [${node.status || ''}]${duration} ${node.data || ''}`
  return [current, ...(node.children || []).flatMap(child => lines(child, depth + 1))]
}

onMounted(load)
</script>

<template>
  <section class="card">
    <h2>Logview</h2>
    <div class="toolbar">
      <input v-model="messageId" placeholder="messageId" style="min-width: 360px" />
      <button @click="load">查询</button>
    </div>
    <p v-if="error" class="error">{{ error }}</p>
    <div v-if="tree">
      <p class="muted">{{ tree.domain }} / {{ tree.ip }} / {{ tree.messageId }}</p>
      <div class="tree">
        <div v-for="(line, index) in lines(tree.message as Node)" :key="index">{{ line }}</div>
      </div>
    </div>
  </section>
</template>
