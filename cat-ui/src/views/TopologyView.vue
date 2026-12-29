<script setup lang="ts">
import { computed, ref } from 'vue'
import { apiGet, errorText, query } from '../api'
import ScopeBar from '../components/ScopeBar.vue'
import TopoGraph from '../components/TopoGraph.vue'
import DataTable from '../components/DataTable.vue'
import { callStats, type Column } from '../columns'
import type { Row } from '../scope'

const columns: Column[] = [{ key: 'from', label: '调用方', link: '/dependency' }, { key: 'to', label: '被调方' }, { key: 'type', label: '类型' }, ...callStats]
const data = ref<{ nodes: Row[]; edges: Row[] } | null>(null)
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
    </div>
    <ScopeBar global global-label="全部应用" @load="load" @error="e => (error = e)">
      <label v-if="!params.domain" class="check"><input v-model="storage" type="checkbox" /> 显示数据库和缓存</label>
    </ScopeBar>
    <p v-if="error" class="banner error">{{ error }}</p>
    <template v-else-if="data">
      <TopoGraph :nodes="nodes" :edges="edges" :focus="params.domain" @select="id => $router.push({ path: '/dependency', query: { domain: id } })" />
      <h3>调用明细</h3>
      <DataTable :columns="columns" :rows="edges" logview />
    </template>
  </section>
</template>
