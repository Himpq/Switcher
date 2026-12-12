<script setup lang="ts">
import { computed } from 'vue'
import AppIcon from './AppIcon.vue'
import type { QuotaWindow } from '../types'
import { formatCountdown } from '../utils/format'

const props = defineProps<{
  quota: QuotaWindow
  now: number
  expandable?: boolean
  expanded?: boolean
  count?: number
}>()

const emit = defineEmits<{
  (e: 'toggle'): void
}>()

const known = computed(() => props.quota.remaining !== null)
const value = computed(() => props.quota.remaining ?? 0)

/** 蓝 = 充足 / 黄 = 偏低 / 红 = 见底 */
const level = computed(() => (value.value >= 50 ? 'high' : value.value >= 20 ? 'mid' : 'low'))

const resetText = computed(() =>
  props.quota.resetAt === null ? '未知' : formatCountdown(props.quota.resetAt - props.now)
)

const display = computed(() => {
  if (props.quota.valueText) {
    return { label: props.quota.label, valueText: props.quota.valueText }
  }
  const match = props.quota.label.match(/^(.*?)\s*·\s*(\d+\s*\/\s*\d+)$/)
  if (match) {
    return { label: match[1].trim(), valueText: match[2].replace(/\s+/g, '') }
  }
  return { label: props.quota.label, valueText: '' }
})
</script>

<template>
  <div class="q">
    <div class="q-head">
      <button
        v-if="expandable"
        type="button"
        class="q-toggle"
        :aria-expanded="expanded"
        title="展开/收起细分模型"
        @click="emit('toggle')"
      >
        <AppIcon :name="expanded ? 'chevron-down' : 'chevron-right'" :size="11" />
        <span class="q-label">{{ display.label }}</span>
        <span v-if="count !== undefined" class="q-count mono">· {{ count }}</span>
      </button>
      <span v-else class="q-label" :title="display.label">{{ display.label }}</span>
      <span class="spacer" />
      <span class="q-reset mono" title="距离重置时间">
        <AppIcon name="clock" :size="11" />
        <span class="q-reset-text">{{ resetText }}</span>
      </span>
      <span
        class="q-val mono"
        :class="{ ratio: !!display.valueText }"
        :title="display.valueText ? `余 ${value}%` : undefined"
      >
        <template v-if="display.valueText">{{ display.valueText }}</template>
        <template v-else-if="known"><em>余</em>{{ value }}%</template>
        <template v-else>—</template>
      </span>
    </div>
    <div class="q-track">
      <div class="q-fill" :class="level" :style="{ width: `${value}%` }" />
    </div>
  </div>
</template>

<style scoped>
.q {
  display: flex;
  flex-direction: column;
  gap: 4px;
}

.q-head {
  display: flex;
  align-items: center;
  gap: 6px;
  height: 20px;
  white-space: nowrap;
}

.q-label {
  flex: 0 1 auto;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  font-size: 12px;
}

.q-toggle {
  flex: 0 1 auto;
  min-width: 0;
  display: inline-flex;
  align-items: center;
  gap: 3px;
  height: 20px;
  padding: 0 3px 0 0;
  color: var(--fg);
}

.q-toggle:hover {
  color: var(--text-2);
}

.q-count {
  font-size: 10px;
  color: var(--text-3);
}

.spacer {
  flex: 1;
  min-width: 2px;
}

.q-reset {
  flex: none;
  display: inline-flex;
  align-items: center;
  gap: 4px;
  height: 18px;
  padding: 0 5px;
  background: var(--raised);
  font-size: 11px;
  font-weight: 600;
  color: var(--fg);
}

.q-reset-text {
  white-space: nowrap;
}

.q-val {
  flex: none;
  min-width: 50px;
  text-align: right;
  font-size: 14px;
  font-weight: 800;
}

.q-val.ratio {
  min-width: auto;
  font-size: 12px;
}

.q-val em {
  margin-right: 2px;
  font-family: var(--font-sans);
  font-style: normal;
  font-weight: 400;
  font-size: 10px;
  color: var(--text-3);
}

.q-track {
  position: relative;
  height: 10px;
  border: 1px solid var(--inner-rule);
  background: var(--track);
}

/* 25 / 50 / 75 刻度 */
.q-track::after {
  content: '';
  position: absolute;
  inset: 0;
  background-image: repeating-linear-gradient(
    90deg,
    transparent 0 calc(25% - 1px),
    var(--tick) calc(25% - 1px) 25%
  );
  pointer-events: none;
}

.q-fill {
  height: 100%;
  transition: width 0.25s steps(8);
}

.q-fill.high {
  background: var(--lv-high);
}

.q-fill.mid {
  background: var(--lv-mid);
}

.q-fill.low {
  background: var(--lv-low);
}
</style>
