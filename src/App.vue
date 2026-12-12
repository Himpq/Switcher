<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import AppRail from './components/AppRail.vue'
import WindowBar from './components/WindowBar.vue'
import PlatformPage from './components/PlatformPage.vue'
import ToastHost from './components/ToastHost.vue'
import SettingsPage, { type SettingsTab } from './components/SettingsPage.vue'
import StatsPage from './components/StatsPage.vue'
import { PLATFORMS } from './data/mock'
import { useAccounts } from './composables/useAccounts'
import { useTheme } from './composables/useTheme'
import type { PlatformId } from './types'

const { theme, toggle } = useTheme()
const settingsOpen = ref(false)
const statsOpen = ref(false)
const settingsTab = ref<SettingsTab>('general')
const { accounts } = useAccounts()
const active = ref<PlatformId>(initialPlatform())

/** 默认页：地址栏优先；否则按平台列表挑第一个有账号的 */
function initialPlatform(): PlatformId {
  const fromQuery = new URLSearchParams(location.search).get('p')
  if (fromQuery && PLATFORMS.some((p) => p.id === fromQuery)) return fromQuery as PlatformId
  for (const p of PLATFORMS) {
    if (accounts.some((a) => a.platform === p.id)) return p.id
  }
  return 'codex'
}

/** 平台切换同步到地址栏，方便直达某个平台页 */
watch(active, (id) => {
  const url = new URL(location.href)
  url.searchParams.set('p', id)
  history.replaceState(null, '', url)
})

/** 各平台当前账号的 5H 剩余，喂给侧栏迷你条 */
const currentQuota = computed(() => {
  const out = {} as Record<PlatformId, number | null>
  for (const p of PLATFORMS) {
    const cur = accounts.find((a) => a.platform === p.id && a.isCurrent)
    out[p.id] = cur?.quotas[0]?.remaining ?? null
  }
  return out
})

/** 标题栏显示当前平台名或设置页 */
const barTitle = computed(() =>
  settingsOpen.value
    ? '设置'
    : statsOpen.value
      ? 'Token 统计'
      : (PLATFORMS.find((p) => p.id === active.value)?.name ?? '')
)

function selectPlatform(id: PlatformId) {
  active.value = id
  settingsOpen.value = false
  statsOpen.value = false
}

function openSettings(target: SettingsTab = 'general') {
  settingsTab.value = target
  settingsOpen.value = true
  statsOpen.value = false
}

function toggleRailSettings() {
  if (settingsOpen.value) {
    settingsOpen.value = false
  } else {
    openSettings('general')
  }
}

function toggleRailStats() {
  statsOpen.value = !statsOpen.value
  if (statsOpen.value) settingsOpen.value = false
}
</script>

<template>
  <div class="app">
    <WindowBar :title="barTitle" />
    <AppRail
      :platforms="PLATFORMS"
      :active="active"
      :stats-open="statsOpen"
      :settings-open="settingsOpen"
      :theme="theme"
      :current-quota="currentQuota"
      @update:active="selectPlatform"
      @open-stats="toggleRailStats"
      @toggle-theme="toggle"
      @open-settings="toggleRailSettings"
    />
    <main class="main">
      <SettingsPage v-if="settingsOpen" :initial-tab="settingsTab" @close="settingsOpen = false" />
      <StatsPage v-else-if="statsOpen" @close="statsOpen = false" />
      <PlatformPage v-else :platform-id="active" @open-settings="openSettings(active)" />
    </main>
    <ToastHost />
  </div>
</template>

<style scoped>
.app {
  display: grid;
  grid-template-columns: 56px minmax(0, 1fr);
  grid-template-rows: 36px minmax(0, 1fr);
  height: 100%;
  background: var(--bg);
}

.main {
  min-width: 0;
  height: 100%;
  overflow: hidden;
}
</style>
