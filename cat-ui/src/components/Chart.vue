<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref } from 'vue'
import { fixed } from '../api'

const props = withDefaults(defineProps<{ title: string; labels: string[]; values: (number | null)[]; compare?: (number | null)[]; compareLabel?: string; gap?: boolean; color?: string; height?: number }>(), {
  compare: () => [], compareLabel: '对比', gap: false, color: '#0f5fad', height: 150
})

const W = ref(600)
const figure = ref<SVGElement>()
const observer = new ResizeObserver(([e]) => (W.value = Math.max(200, Math.round(e.contentRect.width))))
onMounted(() => observer.observe(figure.value!))
onBeforeUnmount(() => observer.disconnect())
const PAD = computed(() => Math.max(36, fixed(top.value, 1).length * 7 + 10))
const hover = ref(-1)
const top = computed(() => {
  const max = Math.max(0, ...[...props.values, ...props.compare].map(v => v ?? 0))
  return max === 0 ? 1 : max
})
const x = (i: number) => PAD.value + (props.labels.length < 2 ? 0 : (i * (W.value - PAD.value - 16)) / (props.labels.length - 1))
const y = (v: number) => props.height - 22 - (v / top.value) * (props.height - 32)

function path(values: (number | null)[]) {
  let d = ''
  let pen = false
  values.forEach((v, i) => {
    if (v === null && props.gap) {
      return
    }
    d += `${pen ? 'L' : 'M'}${x(i).toFixed(1)},${y(v ?? 0).toFixed(1)}`
    pen = true
  })
  return d
}

const dots = computed(() => props.values.map((v, i) => ({ v, i })).filter(p => p.v !== null && (props.gap || props.labels.length <= 31)))
const ticks = computed(() => props.labels.map((l, i) => ({ l, i })).filter(t => t.i % Math.max(1, Math.ceil(props.labels.length / Math.max(3, Math.floor(W.value / 80)))) === 0))
const latest = computed(() => {
  if (hover.value >= 0) {
    return hover.value
  }
  return props.values.reduce<number>((last, v, i) => (v === null ? last : i), -1)
})

function track(event: MouseEvent) {
  const box = (event.currentTarget as SVGElement).getBoundingClientRect()
  const px = ((event.clientX - box.left) / box.width) * W.value
  hover.value = Math.min(props.labels.length - 1, Math.max(0, Math.round(((px - PAD.value) / (W.value - PAD.value - 16)) * (props.labels.length - 1))))
}
</script>

<template>
  <figure class="chart">
    <figcaption>
      <strong>{{ title }}</strong>
      <span v-if="latest >= 0" class="muted">{{ labels[latest] }}：{{ values[latest] === null && gap ? '-' : fixed(values[latest] ?? 0) }}<template v-if="compare.length"> · {{ compareLabel }} {{ fixed(compare[latest] ?? 0) }}</template></span>
    </figcaption>
    <svg ref="figure" :height="height" :viewBox="`0 0 ${W} ${height}`" role="img" :aria-label="title" @mousemove="track" @mouseleave="hover = -1">
      <g v-for="f in [0, 0.5, 1]" :key="f">
        <line :x1="PAD" :x2="W - 16" :y1="y(top * f)" :y2="y(top * f)" stroke="#e5e9ef" />
        <text :x="PAD - 6" :y="y(top * f) + 4" text-anchor="end">{{ fixed(top * f, 1) }}</text>
      </g>
      <text v-for="t in ticks" :key="t.i" :x="x(t.i)" :y="height - 6" text-anchor="middle">{{ t.l }}</text>
      <path v-if="compare.length" :d="path(compare)" fill="none" stroke="#98a2b3" stroke-width="1.5" stroke-dasharray="5 4" />
      <path :d="path(values)" fill="none" :stroke="color" stroke-width="2" />
      <circle v-for="p in dots" :key="p.i" :cx="x(p.i)" :cy="y(p.v!)" r="2.5" :fill="color" />
      <line v-if="hover >= 0" :x1="x(hover)" :x2="x(hover)" y1="10" :y2="height - 22" stroke="#c3ccd6" />
    </svg>
  </figure>
</template>
