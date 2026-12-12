<script setup lang="ts">
import { computed } from 'vue'

/** 构建期把 src/assets/icons/*.svg 全部内联，运行时零请求 */
const modules = import.meta.glob('../assets/icons/*.svg', {
  query: '?raw',
  import: 'default',
  eager: true
}) as Record<string, string>

const icons: Record<string, string> = {}
for (const [path, svg] of Object.entries(modules)) {
  const name = path.split('/').pop()!.replace('.svg', '')
  icons[name] = svg
}

const props = withDefaults(defineProps<{ name: string; size?: number }>(), { size: 14 })

const svg = computed(() => icons[props.name] ?? '')
</script>

<template>
  <span class="icon" :style="{ fontSize: `${size}px` }" v-html="svg" />
</template>
