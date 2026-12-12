<script setup lang="ts">
/**
 * 自绘标题栏（Tauri decorations: false）
 * - data-tauri-drag-region 负责拖动，只对带该属性的元素生效
 * - 浏览器里跑 `npm run dev` 时所有操作降级为 no-op，不会报错
 */
import { onBeforeUnmount, onMounted, ref } from 'vue'

defineProps<{ title: string }>()

const isTauri = typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window
const maximized = ref(false)

/* 动态引入，避免纯浏览器环境加载 tauri api 时触发 IPC 探测 */
let win: {
  minimize: () => Promise<void>
  toggleMaximize: () => Promise<void>
  close: () => Promise<void>
  isMaximized: () => Promise<boolean>
  onResized: (cb: () => void) => Promise<() => void>
} | null = null

let unlisten: (() => void) | null = null

onMounted(async () => {
  if (!isTauri) return
  const { getCurrentWindow } = await import('@tauri-apps/api/window')
  win = getCurrentWindow()
  maximized.value = await win.isMaximized()
  unlisten = await win.onResized(async () => {
    maximized.value = (await win?.isMaximized()) ?? false
  })
})

onBeforeUnmount(() => {
  unlisten?.()
})

function minimize() {
  void win?.minimize()
}

function toggleMaximize() {
  void win?.toggleMaximize()
}

function close() {
  void win?.close()
}

/** 双击空白处切换最大化；点在按钮上不触发 */
function onDoubleClick(e: MouseEvent) {
  if ((e.target as HTMLElement).closest('.controls')) return
  toggleMaximize()
}
</script>

<template>
  <header class="bar" data-tauri-drag-region @dblclick="onDoubleClick">
    <span class="brand mono" data-tauri-drag-region>SWITCHER</span>
    <span class="rule" />
    <span class="title mono" data-tauri-drag-region>{{ title }}</span>
    <span class="spacer" data-tauri-drag-region />

    <div class="controls">
      <button class="ctl" title="最小化" aria-label="最小化" @click="minimize">
        <svg viewBox="0 0 10 10" aria-hidden="true">
          <path d="M1 5h8" />
        </svg>
      </button>

      <button
        class="ctl"
        :title="maximized ? '还原' : '最大化'"
        :aria-label="maximized ? '还原' : '最大化'"
        @click="toggleMaximize"
      >
        <svg v-if="!maximized" viewBox="0 0 10 10" aria-hidden="true">
          <rect x="1.5" y="1.5" width="7" height="7" />
        </svg>
        <svg v-else viewBox="0 0 10 10" aria-hidden="true">
          <rect x="1" y="3" width="6" height="6" />
          <path d="M3 3V1h6v6H7" />
        </svg>
      </button>

      <button class="ctl close" title="关闭" aria-label="关闭" @click="close">
        <svg viewBox="0 0 10 10" aria-hidden="true">
          <path d="M2 2l6 6M8 2l-6 6" />
        </svg>
      </button>
    </div>
  </header>
</template>

<style scoped>
.bar {
  grid-column: 1 / -1;
  display: flex;
  align-items: center;
  gap: 10px;
  height: 36px;
  padding-left: 12px;
  border-bottom: 1px solid var(--rule);
  background: var(--bg);
}

.brand {
  font-size: 10px;
  font-weight: 700;
  letter-spacing: 0.14em;
  color: var(--fg);
}

.rule {
  width: 1px;
  height: 12px;
  background: var(--soft);
}

.title {
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  font-size: 10px;
  letter-spacing: 0.04em;
  color: var(--text-3);
  text-transform: uppercase;
}

.spacer {
  flex: 1;
  min-width: 0;
  align-self: stretch;
}

/* ---------- 窗口按钮 ---------- */
.controls {
  display: flex;
  align-self: stretch;
  border-left: 1px solid var(--soft);
}

.ctl {
  display: grid;
  place-items: center;
  width: 44px;
  height: 100%;
  border-left: 1px solid var(--soft);
  color: var(--text-2);
  transition:
    background-color 0.1s,
    color 0.1s;
}

.ctl:first-child {
  border-left: 0;
}

.ctl svg {
  width: 10px;
  height: 10px;
  fill: none;
  stroke: currentColor;
  stroke-width: 1.1;
  shape-rendering: crispEdges;
}

.ctl:hover {
  background: var(--fill);
  color: var(--fg);
}

/* 关闭按钮用反色，和整体黑白语言一致 */
.ctl.close:hover {
  background: var(--inv-bg);
  color: var(--inv-fg);
}

.ctl:active {
  transform: translateY(1px);
}
</style>
