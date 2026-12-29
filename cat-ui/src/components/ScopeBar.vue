<script setup lang="ts">
import { computed, onMounted, ref } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import { apiGet, errorText, query } from '../api'
import { scope, shift, spans } from '../scope'

const props = defineProps<{ global?: boolean; globalLabel?: string; hourOnly?: boolean }>()
const emit = defineEmits<{ (e: 'load', params: Record<string, string>): void; (e: 'error', message: string): void }>()
const route = useRoute()
const router = useRouter()
const domains = ref<string[]>([])
const everyone = ref(!route.query.domain && props.global)
const mode = computed(() => (props.hourOnly ? 'hour' : scope.reportType))

if (route.query.domain) {
  scope.domain = String(route.query.domain)
}
if (route.query.period) {
  scope.period = String(route.query.period)
  scope.follow = false
}
if (route.query.reportType) {
  scope.reportType = String(route.query.reportType)
}

const options = computed(() => (scope.domain && !domains.value.includes(scope.domain) ? [scope.domain, ...domains.value] : domains.value))

async function load() {
  try {
    const reportType = mode.value === 'hour' ? '' : mode.value
    const overview = await apiGet<{ period: string; domains: string[] }>(query('/api/overview', { period: scope.follow ? '' : scope.period, reportType }))
    if (mode.value === 'hour' || !scope.period || scope.follow) {
      // 历史模式下保留小时部分，切回小时模式不跳到零点。
      scope.period = mode.value === 'hour' ? overview.period : (await apiGet<{ period: string }>('/api/overview')).period
    }
    domains.value = overview.domains
    if (!scope.domain && domains.value.length > 0) {
      scope.domain = domains.value[0]
    }
    const domain = everyone.value ? '' : scope.domain
    const params = { domain, period: scope.period, reportType }
    const keep = { ...route.query, domain: domain || undefined, period: scope.follow ? undefined : scope.period, reportType: reportType || undefined }
    router.replace({ query: keep })
    emit('load', params)
  } catch (e) {
    emit('error', errorText(e))
  }
}

function setMode(id: string) {
  scope.reportType = id
  load()
}

function move(step: number) {
  scope.period = shift(scope.period, mode.value, step)
  scope.follow = false
  load()
}

function now() {
  scope.follow = true
  load()
}

function pick(event: Event) {
  const value = (event.target as HTMLSelectElement).value
  everyone.value = !value
  if (value) {
    scope.domain = value
  }
  load()
}

onMounted(load)
defineExpose({ load })
</script>

<template>
  <div class="toolbar scope">
    <label v-if="!global || globalLabel" class="field">应用
      <select :value="everyone ? '' : scope.domain" @change="pick">
        <option v-if="global" value="">{{ globalLabel }}</option>
        <option v-for="item in options" :key="item" :value="item">{{ item }}</option>
      </select>
    </label>
    <div v-if="!hourOnly" class="field-group"><span>周期</span>
      <div class="segmented">
        <button v-for="s in spans" :key="s.id" :class="{ on: mode === s.id }" @click="setMode(s.id)">{{ s.label }}</button>
      </div>
    </div>
    <div class="field-group"><span>{{ mode === 'hour' ? '小时' : '所在日期' }}</span>
      <div class="stepper">
        <button class="plain" title="上一周期" @click="move(-1)">‹</button>
        <input v-model="scope.period" size="16" @change="scope.follow = false" @keyup.enter="scope.follow = false; load()" />
        <button class="plain" title="下一周期" @click="move(1)">›</button>
        <button class="plain" @click="now">现在</button>
      </div>
    </div>
    <slot />
    <button @click="load">查询</button>
  </div>
</template>
