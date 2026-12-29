<script setup lang="ts">
import { toRaw } from 'vue'
import { split, type Field } from '../columns'
import type { Row } from '../scope'

const props = defineProps<{ rows: Row[]; fields: Field[]; add?: string }>()
const blank = (f: Field) => f.init ?? (f.options ? Object.keys(f.options)[0] : f.type === 'bool' ? false : f.type === 'num' ? 0 : f.type === 'opt' ? null : f.type === 'list' || f.type === 'nums' ? [] : '')
const append = () => props.rows.push(Object.fromEntries(props.fields.map(f => [f.key, JSON.parse(JSON.stringify(blank(f)))])))

// 保留正在输入的原文，避免「1,」「0.」被立刻改写。
const typed = new WeakMap<Row, Record<string, string>>()

function input(row: Row, f: Field, v: string) {
  typed.set(toRaw(row), { ...typed.get(toRaw(row)), [f.key]: v })
  if (f.type === 'num') row[f.key] = Number(v) || 0
  else if (f.type === 'opt') row[f.key] = v === '' ? null : Number(v)
  else if (f.type === 'list') row[f.key] = split(v)
  else if (f.type === 'nums') row[f.key] = split(v).map(Number)
  else row[f.key] = v
}
const text = (row: Row, k: string) => typed.get(toRaw(row))?.[k] ?? (Array.isArray(row[k]) ? row[k].join(',') : row[k] ?? '')
</script>

<template>
  <div class="editor">
    <div v-if="rows.length" class="table-wrap">
      <table class="edit">
        <thead><tr><th v-for="f in fields" :key="f.key">{{ f.label }}</th><th /></tr></thead>
        <tbody>
          <tr v-for="(row, i) in rows" :key="i">
            <td v-for="f in fields" :key="f.key">
              <select v-if="f.options" v-model="row[f.key]" :aria-label="f.label"><option v-for="(l, k) in f.options" :key="k" :value="k">{{ l }}</option></select>
              <input v-else-if="f.type === 'bool'" v-model="row[f.key]" type="checkbox" :aria-label="f.label" />
              <input v-else :class="{ long: f.key === 'expression' }" :value="text(row, f.key)" :type="f.type === 'password' ? 'password' : 'text'" :inputmode="f.type === 'num' || f.type === 'opt' ? 'decimal' : undefined" :autocomplete="f.type === 'password' ? 'new-password' : 'off'" :placeholder="f.hint" :aria-label="f.label" @input="input(row, f, ($event.target as HTMLInputElement).value)" />
            </td>
            <td><button class="plain" @click="rows.splice(i, 1)">删除</button></td>
          </tr>
        </tbody>
      </table>
    </div>
    <button class="plain" @click="append">{{ add || '新增' }}</button>
  </div>
</template>
