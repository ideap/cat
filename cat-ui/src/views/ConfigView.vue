<script setup lang="ts">
import { onMounted, reactive, ref } from 'vue'
import { apiGet, apiPut } from '../api'

const form = reactive({
  advertiseIp: '',
  sample: 1,
  logviewKeepHours: 24,
  longTransactionMs: 1000,
  tcpPort: 2280,
  httpPort: 8080,
  logviewDir: ''
})
const message = ref('')
const error = ref('')

async function load() {
  error.value = ''
  const data = await apiGet<typeof form>('/api/config')
  Object.assign(form, data)
}

async function save() {
  error.value = ''
  message.value = ''
  try {
    const data = await apiPut<typeof form>('/api/config', form)
    Object.assign(form, data)
    message.value = '已保存'
  } catch (e) {
    error.value = e instanceof Error ? e.message : String(e)
  }
}

onMounted(load)
</script>

<template>
  <section class="card">
    <div class="page-head">
      <div>
        <h2>运行配置</h2>
        <p class="muted">TCP {{ form.tcpPort }} / HTTP {{ form.httpPort }} / Logview {{ form.logviewDir }}</p>
      </div>
    </div>
    <div class="form-grid">
      <label class="field">对外 IP
        <input v-model="form.advertiseIp" />
      </label>
      <label class="field">采样率
        <input v-model.number="form.sample" type="number" step="0.1" min="0" max="1" />
      </label>
      <label class="field">Logview 保留小时
        <input v-model.number="form.logviewKeepHours" type="number" min="1" />
      </label>
      <label class="field">长调用阈值(ms)
        <input v-model.number="form.longTransactionMs" type="number" min="1" />
      </label>
    </div>
    <div class="form-actions">
      <button @click="save">保存</button>
    </div>
    <p v-if="message" class="banner ok">{{ message }}</p>
    <p v-if="error" class="banner error">{{ error }}</p>
  </section>
</template>
