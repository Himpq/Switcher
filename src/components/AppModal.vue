<script setup lang="ts">
import { onBeforeUnmount, onMounted } from 'vue'
import AppIcon from './AppIcon.vue'

const props = defineProps<{
  open: boolean
  title: string
  wide?: boolean
}>()

const emit = defineEmits<{ (e: 'close'): void }>()

let downOnOverlay = false

function onOverlayDown(e: MouseEvent) {
  downOnOverlay = e.target === e.currentTarget
}

function onOverlayClick(e: MouseEvent) {
  const shouldClose = downOnOverlay && e.target === e.currentTarget
  downOnOverlay = false
  if (shouldClose) emit('close')
}

function onKey(e: KeyboardEvent) {
  if (e.key === 'Escape' && props.open) emit('close')
}

onMounted(() => window.addEventListener('keydown', onKey))
onBeforeUnmount(() => window.removeEventListener('keydown', onKey))
</script>

<template>
  <Teleport to="body">
    <div v-if="open" class="overlay" @mousedown="onOverlayDown" @click="onOverlayClick">
      <div class="dialog" :class="{ wide }" role="dialog" aria-modal="true" :aria-label="title">
        <header class="dialog-head" data-tauri-drag-region>
          <span class="dialog-title" data-tauri-drag-region>{{ title }}</span>
          <button class="icon-btn ghost" aria-label="关闭" @click="emit('close')">
            <AppIcon name="x" :size="13" />
          </button>
        </header>
        <div class="dialog-body">
          <slot />
        </div>
        <footer v-if="$slots.actions" class="dialog-foot">
          <slot name="actions" />
        </footer>
      </div>
    </div>
  </Teleport>
</template>

<style scoped>
.overlay {
  position: fixed;
  top: 36px;
  left: 0;
  right: 0;
  bottom: 0;
  z-index: 60;
  display: grid;
  place-items: center;
  padding: 24px;
  background: var(--overlay);
}

.dialog {
  display: flex;
  flex-direction: column;
  width: min(340px, 100%);
  max-width: 100%;
  max-height: 100%;
  border: 1px solid var(--rule);
  background: var(--bg);
  box-shadow: 4px 4px 0 var(--rule);
}

.dialog.wide {
  width: 520px;
  height: 400px;
}

.dialog-head {
  flex: none;
  display: flex;
  align-items: center;
  justify-content: space-between;
  height: 36px;
  padding: 0 6px 0 14px;
  border-bottom: 1px solid var(--rule);
}

.dialog-title {
  flex: 1;
  min-width: 0;
  font-size: 12px;
  font-weight: 700;
  letter-spacing: 0.04em;
}

.dialog-body {
  flex: 1;
  min-height: 0;
  overflow-y: auto;
  padding: 16px;
  font-size: 12px;
  line-height: 1.6;
}

.dialog-foot {
  flex: none;
  display: flex;
  justify-content: flex-end;
  gap: 8px;
  padding: 10px 14px;
  border-top: 1px solid var(--rule);
}
</style>
