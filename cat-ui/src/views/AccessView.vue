<script setup lang="ts">
import { computed, onMounted, ref } from 'vue'
import { apiGet, apiPut, errorText } from '../api'
import type { Field } from '../columns'
import EditTable from '../components/EditTable.vue'
import DataTable from '../components/DataTable.vue'
import { can, type Row } from '../scope'

const data = ref<Row | null>(null)
const users = ref<Row[]>([])
const roles = ref<Row[]>([])
const resources = ref<Row[]>([])
const note = ref({ text: '', ok: true })
const pairs = (m: Record<string, number>) => Object.entries(m).map(([key, level]) => ({ key, level }))
const mapOf = (rows: Row[]) => Object.fromEntries(rows.filter(r => r.key).map(r => [r.key, r.level]))

async function load() {
  const d = await apiGet<Row>('/api/access')
  if (d.enabled) {
    users.value = d.access.users.map((u: Row) => ({ ...u, password: '' }))
    roles.value = pairs(d.access.roles).sort((a, b) => a.level - b.level)
    resources.value = pairs(d.access.resources)
  }
  data.value = d
}

async function run(action: () => Promise<void>, done = '') {
  note.value = { text: '', ok: true }
  try {
    await action()
    note.value = { text: done, ok: true }
  } catch (e) {
    note.value = { text: errorText(e), ok: false }
  }
}
onMounted(() => run(load))
const save = () => run(async () => {
  await apiPut('/api/access', { users: users.value, roles: mapOf(roles.value), resources: mapOf(resources.value) })
  await load()
}, '已保存')

const userFields = computed<Field[]>(() => [
  { key: 'name', label: '用户名' },
  { key: 'role', label: '角色级别', type: 'num', init: roles.value[0]?.level ?? 1 },
  { key: 'password', label: '密码（留空不修改）', type: 'password', hint: data.value?.ldap ? '无本地密码时用 LDAP' : '至少 8 位' }
])
const roleName = (level: number) => roles.value.find(r => r.level === level)?.key || ''
const effective = computed(() => pairs(data.value?.effective || {}).map(r => ({ ...r, role: r.level ? roleName(r.level) || '-' : '公开' })))
</script>

<template>
  <section class="card">
    <div class="page-head">
      <div><h2>用户与权限</h2><p class="muted">用户级别不低于接口要求的级别即可访问。内置管理员为 100 级</p></div>
      <button v-if="data?.enabled" :disabled="!can('auth:access:update')" @click="save">保存权限</button>
    </div>
    <p v-if="note.text" class="banner" :class="note.ok ? 'ok' : 'error'">{{ note.text }}</p>
    <p v-if="data && !data.enabled" class="banner warn">未启用登录。设置环境变量 CAT_ADMIN_PASSWORD 并重启后，可以在这里管理用户和角色。</p>
    <template v-if="data?.enabled">
      <h3>用户</h3>
      <p class="muted">已设置本地密码：{{ data.localUsers.join('、') || '无' }}。{{ data.ldap ? 'LDAP 已启用。' : '' }}</p>
      <EditTable :rows="users" :fields="userFields" add="新增用户" />
      <h3>角色</h3>
      <EditTable :rows="roles" :fields="[{ key: 'key', label: '角色名' }, { key: 'level', label: '级别', type: 'num', init: 1 }]" add="新增角色" />
      <h3>接口权限覆盖</h3>
      <p class="muted">支持 report:* 和 *:*:update 这样的通配，精确匹配优先；0 表示公开。</p>
      <EditTable :rows="resources" :fields="[{ key: 'key', label: '权限码', hint: 'report:*' }, { key: 'level', label: '所需级别', type: 'num', init: 1 }]" add="新增覆盖" />
      <h3>当前生效</h3>
      <div class="scroll"><DataTable :columns="[{ key: 'key', label: '权限码' }, { key: 'level', label: '所需级别', format: 'int' }, { key: 'role', label: '对应角色' }]" :rows="effective" /></div>
    </template>
  </section>
</template>
