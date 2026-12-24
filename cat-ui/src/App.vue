<template>
  <div class="layout">
    <aside class="nav">
      <div class="brand">
        <h1>CAT</h1>
        <p>采集与小时报表</p>
      </div>
      <router-link to="/">概览</router-link>
      <router-link to="/transaction">Transaction</router-link>
      <router-link to="/event">Event</router-link>
      <router-link to="/problem">Problem</router-link>
      <router-link to="/heartbeat">Heartbeat</router-link>
      <router-link to="/logview">Logview</router-link>
      <router-link to="/config">配置</router-link>
    </aside>
    <main class="main">
      <router-view />
    </main>
  </div>
</template>
