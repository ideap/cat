<script setup lang="ts">
import { computed, onMounted, ref } from 'vue'
import { useRoute } from 'vue-router'
import { apiGet, apiPost, errorText } from './api'
import { groupOf, sidebar, topnav } from './nav'

const route = useRoute()
const current = computed(() => groupOf(route.path))
const inReports = computed(() => !current.value || sidebar.includes(current.value))
const session = ref<{ enabled: boolean; user: string | null }>({ enabled: false, user: null })
const asking = ref(false)
const user = ref('')
const password = ref('')
const loginError = ref('')
const generation = ref(0)

async function check() {
  session.value = await apiGet<typeof session.value>('/api/session').catch(() => session.value)
}

async function login() {
  loginError.value = ''
  try {
    await apiPost('/api/login', { user: user.value, password: password.value })
    asking.value = false
    password.value = ''
    await check()
    generation.value++
  } catch (e) {
    loginError.value = errorText(e)
  }
}

async function logout() {
  await apiPost('/api/logout', {})
  await check()
  generation.value++
}

onMounted(check)
</script>

<template>
  <header class="topbar">
    <router-link to="/" class="logo">CAT</router-link>
    <nav>
      <router-link to="/" :class="{ on: inReports }">报表</router-link>
      <router-link v-for="g in topnav" :key="g.label" :to="g.pages[0].path" :class="{ on: current === g }">{{ g.label }}</router-link>
    </nav>
    <div v-if="session.enabled" class="account">
      <template v-if="session.user">{{ session.user }} <button class="plain" @click="logout">退出</button></template>
      <button v-else @click="asking = !asking">登录</button>
      <form v-if="asking" class="login" @submit.prevent="login">
        <input v-model="user" placeholder="用户名" autocomplete="username" />
        <input v-model="password" type="password" placeholder="密码" autocomplete="current-password" />
        <button type="submit">确定</button>
        <span v-if="loginError" class="fail">{{ loginError }}</span>
      </form>
    </div>
  </header>
  <div class="layout" :class="{ wide: !inReports }">
    <aside v-if="inReports" class="nav">
      <router-link v-for="g in sidebar" :key="g.label" :to="g.pages[0].path" :class="{ active: current === g }">{{ g.label }}</router-link>
    </aside>
    <main class="main">
      <div v-if="current && current.pages.length > 1" class="tabs">
        <router-link v-for="p in current.pages" :key="p.path" :to="route.query.messageId && current.label === 'Logview' ? { path: p.path, query: { messageId: route.query.messageId } } : p.path">{{ p.label }}</router-link>
      </div>
      <router-view :key="`${route.path}#${generation}`" />
    </main>
  </div>
</template>
