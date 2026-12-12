<script setup lang="ts">
import AppIcon from './AppIcon.vue'
import type { PlatformId, PlatformMeta } from '../types'
import type { Theme } from '../composables/useTheme'

defineProps<{
  platforms: PlatformMeta[]
  active: PlatformId
  statsOpen?: boolean
  settingsOpen?: boolean
  theme: Theme
  /** 各平台当前账号的 5H 剩余（0-100，null 未知），用于侧栏迷你条 */
  currentQuota: Record<PlatformId, number | null>
}>()

defineEmits<{
  (e: 'update:active', id: PlatformId): void
  (e: 'open-stats'): void
  (e: 'toggle-theme'): void
  (e: 'open-settings'): void
}>()
function miniLevel(val: number | null) {
  if (val === null) return ''
  return val >= 50 ? 'high' : val >= 20 ? 'mid' : 'low'
}
</script>

<template>
  <nav class="rail">
    <div class="rail-item brand" title="Switcher">
      <AppIcon name="arrow-left-right" :size="18" />
    </div>

    <div class="group">
      <button
        v-for="p in platforms"
        :key="p.id"
        class="rail-item"
        :class="{ active: !settingsOpen && !statsOpen && p.id === active }"
        :title="p.name"
        :aria-label="p.name"
        :aria-current="!settingsOpen && !statsOpen && p.id === active ? 'page' : undefined"
        @click="$emit('update:active', p.id)"
      >
        <!-- 品牌图标保持原色 -->
        <AppIcon :name="p.icon" :size="20" />
        <span class="mini" :class="{ unknown: currentQuota[p.id] === null }">
          <i :class="miniLevel(currentQuota[p.id])" :style="{ width: `${currentQuota[p.id] ?? 0}%` }" />
        </span>
      </button>
    </div>

    <div class="spacer" />

    <button
      class="rail-item"
      :class="{ active: statsOpen }"
      title="Token 统计"
      aria-label="Token 统计"
      :aria-current="statsOpen ? 'page' : undefined"
      @click="$emit('open-stats')"
    >
      <AppIcon name="bar-chart-2" :size="18" />
    </button>

    <button
      class="rail-item"
      :class="{ active: settingsOpen }"
      title="设置"
      aria-label="设置"
      :aria-current="settingsOpen ? 'page' : undefined"
      @click="$emit('open-settings')"
    >
      <AppIcon name="settings-2" :size="18" />
    </button>

    <button
      class="rail-item"
      :title="theme === 'light' ? '切换到纯黑' : '切换到纯白'"
      :aria-label="theme === 'light' ? '切换到纯黑' : '切换到纯白'"
      @click="$emit('toggle-theme')"
    >
      <AppIcon :name="theme === 'light' ? 'moon' : 'sun'" :size="18" />
    </button>
  </nav>
</template>

<style scoped>
.rail {
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 8px;
  width: 56px;
  padding: 10px 0;
  border-right: 1px solid var(--rule);
  background: var(--bg);
}

/* 所有方块同尺寸、同轴线，保证左对齐 */
.rail-item {
  position: relative;
  display: grid;
  place-items: center;
  width: 40px;
  height: 40px;
  flex: none;
  border: 1px solid transparent;
  color: var(--fg);
  transition:
    background-color 0.1s,
    border-color 0.1s,
    color 0.1s;
}

.brand {
  border-color: var(--brand-line);
  background: var(--brand-bg);
  color: var(--brand-fg);
  margin-bottom: 4px;
}

.group {
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 8px;
  width: 100%;
}

.spacer {
  flex: 1;
}

button.rail-item:hover {
  background: var(--fill);
}

/* 选中：只加一圈强调色描边，图标保留原色 */
button.rail-item.active {
  border-color: var(--accent-line);
}

/* 当前账号 5H 剩余迷你条 */
.mini {
  position: absolute;
  left: 7px;
  right: 7px;
  bottom: 3px;
  height: 2px;
}

.mini::before {
  content: '';
  position: absolute;
  inset: 0;
  background: var(--fg);
  opacity: 0.16;
}

.mini i {
  position: relative;
  display: block;
  height: 100%;
  background: var(--lv-high);
}

.mini i.high {
  background: var(--lv-high);
}

.mini i.mid {
  background: var(--lv-mid);
}

.mini i.low {
  background: var(--lv-low);
}

.mini.unknown::before {
  background: repeating-linear-gradient(90deg, var(--rule) 0 2px, transparent 2px 4px);
  opacity: 0.35;
}

.mini.unknown i {
  display: none;
}
</style>
