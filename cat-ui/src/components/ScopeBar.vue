<script setup lang="ts">
import { computed, onMounted, ref } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import { apiGet, errorText, query } from '../api'
import { customEnd, customHours, scope, shift, spans } from '../scope'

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

const end = computed(() => customEnd(mode.value))

function setMode(id: string) {
  if (id === 'custom') {
    if (!scope.period) return
    // 默认看最近 24 小时，含当前小时。
    scope.reportType = `custom_${shift(scope.period, 'hour', 1)}`
    scope.period = shift(scope.period, 'hour', -23)
    scope.follow = false
  } else {
    scope.reportType = id
  }
  load()
}

function move(step: number) {
  const by = end.value ? customHours(scope.period, mode.value) * step : step
  if (end.value) scope.reportType = `custom_${shift(end.value, 'hour', by)}`
  scope.period = shift(scope.period, end.value ? 'hour' : mode.value, by)
  scope.follow = false
  load()
}

function setEdge(event: Event, last: boolean) {
  const value = (event.target as HTMLInputElement).value
  if (!value) return
  const hour = `${value.slice(0, 13)}:00`
  if (last) scope.reportType = `custom_${hour}`
  else scope.period = hour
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
        <button v-for="s in spans" :key="s.id" :class="{ on: mode === s.id || (s.id === 'custom' && !!end) }" @click="setMode(s.id)">{{ s.label }}</button>
      </div>
    </div>
    <div v-if="end" class="field-group"><span>起止时间（不含结束时刻）</span>
      <div class="stepper">
        <button class="plain" title="上一周期" @click="move(-1)">‹</button>
        <input type="datetime-local" aria-label="开始时间" :value="scope.period" @change="setEdge($event, false)" />
        <input type="datetime-local" aria-label="结束时间" :value="end" @change="setEdge($event, true)" />
        <button class="plain" title="下一周期" @click="move(1)">›</button>
      </div>
    </div>
    <div v-else class="field-group"><span>{{ mode === 'hour' ? '小时' : '所在日期' }}</span>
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
