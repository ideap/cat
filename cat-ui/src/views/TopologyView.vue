<script setup lang="ts">
import { computed, ref } from 'vue'
import { apiGet, errorText, query } from '../api'
import ScopeBar from '../components/ScopeBar.vue'
import TopoGraph from '../components/TopoGraph.vue'
import DataTable from '../components/DataTable.vue'
import { callStats, type Column } from '../columns'
import type { Row } from '../scope'

const columns: Column[] = [{ key: 'from', label: '调用方', link: '/dependency' }, { key: 'to', label: '被调方' }, { key: 'type', label: '类型' }, ...callStats]
const data = ref<{ nodes: Row[]; edges: Row[]; columns: Record<string, number> } | null>(null)
const board = ref(false)
const error = ref('')
const storage = ref(false)
const params = ref<Record<string, string>>({})

async function load(p: Record<string, string>) {
  error.value = ''
  params.value = p
  try {
    data.value = await apiGet(query('/api/topology', p))
  } catch (e) {
    error.value = errorText(e)
  }
}

const sections = computed(() => {
  const out = new Map<string, Row[]>()
  for (const n of (data.value?.nodes || []).filter(n => storage.value || n.kind === 'app')) {
    const g = n.group || (n.kind === 'app' ? '未分组' : n.kind)
    out.set(g, [...(out.get(g) || []), n])
  }
  return [...out.entries()]
})
const edges = computed(() => (data.value?.edges || []).filter(e => storage.value || params.value.domain || e.type === 'RPC' || !data.value!.edges.some(x => x.type === 'RPC')))
const nodes = computed(() => (data.value?.nodes || []).filter(n => edges.value.some(e => e.from === n.id || e.to === n.id)))
</script>

<template>
  <section class="card">
    <div class="page-head">
      <div>
        <h2>Topology</h2>
        <p class="muted">服务调用拓扑，连线标注调用次数和平均耗时，点击应用查看该应用的依赖</p>
      </div>
      <div v-if="!params.domain" class="segmented"><button :class="{ on: !board }" @click="board = false">拓扑图</button><button :class="{ on: board }" @click="board = true">分组大盘</button></div>
    </div>
    <ScopeBar global global-label="全部应用" @load="load" @error="e => (error = e)">
      <label v-if="!params.domain" class="check"><input v-model="storage" type="checkbox" /> 显示数据库和缓存</label>
    </ScopeBar>
    <p v-if="error" class="banner error">{{ error }}</p>
    <template v-else-if="data">
      <div v-if="board && !params.domain">
        <div v-if="!sections.length" class="empty">当前条件下没有调用关系</div>
        <div v-for="[g, list] in sections" :key="g">
          <h3>{{ g }}</h3>
          <div class="cells" :style="{ gridTemplateColumns: `repeat(${data.columns[g] || data.columns.default || 6}, minmax(0, 1fr))` }">
            <component :is="n.kind === 'app' ? 'router-link' : 'div'" v-for="n in list" :key="n.id" :to="n.kind === 'app' ? { path: '/dependency', query: { domain: n.id } } : undefined" class="cell" :class="n.health" :title="n.id">{{ n.id }}<small>被调 {{ n.count }} · 失败 {{ n.failCount }}</small></component>
          </div>
        </div>
      </div>
      <TopoGraph v-else :nodes="nodes" :edges="edges" :focus="params.domain" @select="id => $router.push({ path: '/dependency', query: { domain: id } })" />
      <h3>调用明细</h3>
      <DataTable :columns="columns" :rows="edges" logview />
    </template>
  </section>
</template>
