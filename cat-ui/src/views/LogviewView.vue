<script setup lang="ts">
import { computed, onMounted, ref, watch } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import { apiGet } from '../api'

interface Node {
  kind: string
  timestamp?: number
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
  time: string
}

const route = useRoute()
const router = useRouter()
const messageId = ref(String(route.query.messageId || ''))
const tree = ref<Record<string, any> | null>(null)
const error = ref('')

async function load() {
  error.value = ''
  tree.value = null
  if (!messageId.value) {
    return
  }
  await router.replace({ path: '/logview', query: { messageId: messageId.value } })
  try {
    tree.value = await apiGet<Record<string, any>>(`/api/logview?messageId=${encodeURIComponent(messageId.value)}`)
  } catch (e) {
    error.value = e instanceof Error ? e.message : String(e)
  }
}

function stamp(ms?: number) {
  if (!ms) return ''
  return `${new Date(ms).toTimeString().slice(0, 8)}.${String(ms % 1000).padStart(3, '0')}`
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
    time: stamp(node.timestamp),
    duration: node.durationMicros ? `${Math.round(node.durationMicros / 1000)}ms` : ''
  }
  return [current, ...(node.children || []).flatMap(child => rows(child, depth + 1))]
}

const lines = computed(() => rows(tree.value?.message as Node))

onMounted(load)
watch(() => route.query.messageId, id => {
  if (route.path === '/logview' && id && id !== messageId.value) {
    messageId.value = String(id)
    load()
  }
})
const link = (id: string) => ({ path: '/logview', query: { messageId: id } })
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
        <input v-model="messageId" placeholder="messageId" @keyup.enter="load" />
      </label>
      <button @click="load">查询</button>
    </div>
    <p v-if="error" class="banner error">{{ error }}</p>
    <div v-else-if="!messageId" class="empty">输入 messageId 后查询</div>
    <div v-else-if="tree">
      <p class="meta">
        <span>{{ tree.domain }}</span>
        <span>{{ tree.ip }}</span>
        <span v-if="tree.hostName">主机 {{ tree.hostName }}</span>
        <span v-if="tree.threadName">线程 {{ tree.threadName }}</span>
        <span v-if="tree.message?.timestamp">{{ new Date(tree.message.timestamp).toLocaleString() }}</span>
        <span class="mono">{{ tree.messageId }}</span>
      </p>
      <p class="meta">
        <router-link :to="{ path: '/trace', query: { messageId: tree.messageId } }">查看完整调用链</router-link>
        <span v-if="tree.rootMessageId && tree.rootMessageId !== tree.messageId">Root <router-link class="mono" :to="link(tree.rootMessageId)">{{ tree.rootMessageId }}</router-link></span>
        <span v-if="tree.parentMessageId">Parent <router-link class="mono" :to="link(tree.parentMessageId)">{{ tree.parentMessageId }}</router-link></span>
      </p>
      <div class="tree">
        <div v-for="(row, index) in lines" :key="index" class="tree-row" :class="{ block: row.data.includes('\n') }">
          <div class="tree-name" :style="{ paddingLeft: `${row.depth * 16}px` }">
            <span class="stamp">{{ row.time }}</span><span class="kind" :class="row.kind">{{ row.kind }}</span>{{ row.type }}:{{ row.name }}
          </div>
          <div class="tree-status" :class="{ bad: row.status && row.status !== '0' }" :title="row.status || '-'">{{ row.status || '-' }}</div>
          <div class="tree-duration">{{ row.duration || '-' }}</div>
          <div v-if="row.type === 'RemoteCall' && row.data" class="tree-data"><router-link :to="link(row.data)">{{ row.data }}</router-link></div>
          <pre v-else-if="row.data.includes('\n')" class="tree-stack">{{ row.data.trimEnd() }}</pre>
          <div v-else class="tree-data">{{ row.data }}</div>
        </div>
      </div>
    </div>
  </section>
</template>
