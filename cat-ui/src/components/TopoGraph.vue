<script setup lang="ts">
import { computed } from 'vue'
import { fixed, percent } from '../api'
import type { Row } from '../scope'

const props = defineProps<{ nodes: Row[]; edges: Row[]; focus?: string }>()
const emit = defineEmits<{ (e: 'select', id: string): void }>()
const colors: Record<string, string> = { ok: '#12a150', warning: '#e08a00', error: '#d92d20' }
const BW = 170
const BH = 46

/** 按调用方向分层，有环时限制层数。 */
const graph = computed(() => {
  const layer = new Map<string, number>(props.nodes.map(n => [n.id, 0]))
  if (props.focus && layer.has(props.focus)) {
    layer.set(props.focus, 1)
    for (const e of props.edges) {
      if (e.from === props.focus && e.to !== props.focus) layer.set(e.to, 2)
    }
  } else {
    for (let round = 0; round < 6; round++) {
      for (const e of props.edges) {
        const next = (layer.get(e.from) || 0) + 1
        if (e.from !== e.to && next > (layer.get(e.to) || 0) && next < 6) layer.set(e.to, next)
      }
    }
  }
  const used = [...new Set(layer.values())].sort((a, b) => a - b)
  const order = new Map<string, number>()
  // 跟随上游节点的顺序排列，减少交叉。
  const rank = (id: string) => {
    const from = props.edges.filter(e => e.to === id && order.has(e.from)).map(e => order.get(e.from)!)
    return from.length ? from.reduce((a, b) => a + b, 0) / from.length : 0
  }
  const columns = used.map(l => {
    const col = props.nodes.filter(n => layer.get(n.id) === l).sort((a, b) => rank(a.id) - rank(b.id))
    col.forEach((n, i) => order.set(n.id, i - (col.length - 1) / 2))
    return col
  })
  const height = Math.max(1, ...columns.map(c => c.length)) * (BH + 26) + 30
  const gap = 170
  const width = columns.length * (BW + gap) - gap + 40
  const at = new Map<string, { x: number; y: number }>()
  columns.forEach((col, i) => col.forEach((n, j) => at.set(n.id, { x: 20 + i * (BW + gap), y: (height - col.length * (BH + 26)) / 2 + j * (BH + 26) + 13 })))
  const edges = props.edges.filter(e => at.has(e.from) && at.has(e.to)).map(e => {
    const a = at.get(e.from)!
    const b = at.get(e.to)!
    const forward = b.x > a.x
    const x1 = forward ? a.x + BW : a.x + BW / 2
    const y1 = forward ? a.y + BH / 2 : a.y + BH
    const x2 = forward ? b.x : b.x + BW / 2
    const y2 = forward ? b.y + BH / 2 : b.y + BH
    const mid = (x1 + x2) / 2
    if (b.x - a.x > BW + gap) {
      // 跨层的边从中间节点之间的空隙穿过。
      const between = [...at.values()].filter(p => p.x > a.x && p.x < b.x)
      const left = Math.min(...between.map(p => p.x))
      const right = Math.max(...between.map(p => p.x)) + BW
      const lane = between.map(p => p.y - 13).sort((p, q) => Math.abs(p - y2) - Math.abs(q - y2))[0]
      const one = (x1 + left) / 2
      const two = (right + x2) / 2
      const d = `M${x1},${y1} C${one},${y1} ${one},${lane} ${left},${lane} L${right},${lane} C${two},${lane} ${two},${y2} ${x2},${y2}`
      return { e, d, lx: (left + right) / 2, ly: lane + 4 }
    }
    const d = forward ? `M${x1},${y1} C${mid},${y1} ${mid},${y2} ${x2},${y2}` : `M${x1},${y1} C${x1},${y1 + 50} ${x2},${y2 + 50} ${x2},${y2}`
    const t = props.edges.filter(o => o.from === e.from).length > 1 ? 0.68 : 0.32
    const ease = t < 0.5 ? 2 * t * t : 1 - 2 * (1 - t) * (1 - t)
    return { e, d, lx: forward ? x1 + (x2 - x1) * t : mid, ly: forward ? y1 + (y2 - y1) * ease + 4 : Math.max(y1, y2) + 34 }
  })
  return { width, height: height + 30, edges, nodes: props.nodes.map(n => ({ n, ...at.get(n.id)! })) }
})
const short = (s: string) => (s.length > 22 ? `${s.slice(0, 21)}…` : s)
</script>

<template>
  <div v-if="edges.length === 0" class="empty">当前条件下没有调用关系</div>
  <div v-else class="topo">
    <svg :width="graph.width" :height="graph.height" :viewBox="`0 0 ${graph.width} ${graph.height}`" role="img" aria-label="服务拓扑">
      <defs>
        <marker v-for="(c, k) in colors" :id="`arrow-${k}`" :key="k" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="7" markerHeight="7" orient="auto">
          <path d="M0,0 L10,5 L0,10 z" :fill="c" />
        </marker>
      </defs>
      <g v-for="(g, i) in graph.edges" :key="i">
        <title>{{ g.e.from }} → {{ g.e.to }}：{{ g.e.count }} 次，失败 {{ percent(g.e.failPercent) }}，平均 {{ fixed(g.e.avg) }}ms</title>
        <path :d="g.d" fill="none" :stroke="colors[g.e.health] || colors.ok" stroke-width="2" :marker-end="`url(#arrow-${g.e.health || 'ok'})`" />
        <text :x="g.lx" :y="g.ly" text-anchor="middle" class="edge-label">{{ g.e.count }} / {{ fixed(g.e.avg, 0) }}ms</text>
      </g>
      <g v-for="g in graph.nodes" :key="g.n.id" :transform="`translate(${g.x},${g.y})`" class="node" @click="g.n.kind === 'app' && emit('select', g.n.id)">
        <title>{{ g.n.id }}</title>
        <rect :width="BW" :height="BH" rx="8" :fill="g.n.id === focus ? '#e8f1fb' : g.n.kind === 'app' ? '#fff' : '#f4f1fb'" :stroke="colors[g.n.health] || colors.ok" stroke-width="2" />
        <text :x="BW / 2" y="20" text-anchor="middle" class="node-name">{{ short(g.n.id) }}</text>
        <text :x="BW / 2" y="36" text-anchor="middle">{{ g.n.kind === 'app' ? '应用' : g.n.kind }}{{ g.n.failCount ? ` · 失败 ${percent(g.n.failPercent)}` : '' }}</text>
      </g>
    </svg>
  </div>
</template>
