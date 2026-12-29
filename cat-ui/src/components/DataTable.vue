<script setup lang="ts">
import { computed, ref } from 'vue'
import { fixed, percent } from '../api'
import type { Row } from '../scope'
import type { Column } from '../columns'

const props = defineProps<{ columns: Column[]; rows: Row[]; logview?: boolean; pickable?: boolean; empty?: string }>()
const emit = defineEmits<{ (e: 'pick', row: Row): void }>()
const sort = ref({ key: '', desc: true })

const numeric = (c: Column) => !!c.format
const sorted = computed(() => {
  const { key, desc } = sort.value
  if (!key) {
    return props.rows.slice(0, 1000)
  }
  const dir = desc ? -1 : 1
  return [...props.rows].sort((a, b) => (typeof a[key] === 'number' ? a[key] - b[key] : String(a[key] ?? '').localeCompare(String(b[key] ?? ''))) * dir).slice(0, 1000)
})

function order(c: Column) {
  sort.value = { key: c.key, desc: sort.value.key === c.key ? !sort.value.desc : numeric(c) }
}

function show(c: Column, row: Row) {
  const v = row[c.key]
  switch (c.format) {
    case 'pct': return percent(v)
    case 'num': return fixed(v)
    case 'int': return v ?? '-'
    default: return Array.isArray(v) ? v.join(', ') : c.map?.[v] ?? v ?? '-'
  }
}
</script>

<template>
  <div v-if="rows.length === 0" class="empty">{{ empty || '当前条件下没有数据' }}</div>
  <div v-else class="table-wrap">
    <table class="report">
      <thead>
        <tr>
          <th v-for="c in columns" :key="c.key" class="sortable" :class="{ num: numeric(c) }" @click="order(c)">{{ c.label }}{{ sort.key === c.key ? (sort.desc ? ' ↓' : ' ↑') : '' }}</th>
          <th v-if="logview">Logview</th>
        </tr>
      </thead>
      <tbody>
        <tr v-for="(row, i) in sorted" :key="i">
          <td v-for="(c, j) in columns" :key="c.key" :class="{ num: numeric(c), fail: c.alert && Number(row[c.key]) > 0 }">
            <span v-if="row.health && j === 0" class="dot" :class="row.health" />
            <a v-if="c.href && row[c.href]" :href="row[c.href]" target="_blank" rel="noopener">{{ show(c, row) }}</a>
            <router-link v-else-if="c.link" :to="{ path: c.link, query: { domain: row[c.key] } }">{{ show(c, row) }}</router-link>
            <a v-else-if="pickable && !c.format && !c.map" href="#" @click.prevent="emit('pick', row)">{{ show(c, row) }}</a>
            <template v-else>{{ show(c, row) }}</template>
          </td>
          <td v-if="logview"><router-link v-if="row.sampleMessageId" :to="{ path: '/logview', query: { messageId: row.sampleMessageId } }" :title="row.sampleMessageId">查看</router-link></td>
        </tr>
      </tbody>
    </table>
  </div>
</template>
