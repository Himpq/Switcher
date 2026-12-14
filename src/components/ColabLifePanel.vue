<script setup lang="ts">
import { onMounted } from 'vue'
import AppIcon from './AppIcon.vue'
import { isTauri } from '../services/backend'
import { useColabWorkspace } from '../composables/useColabWorkspace'
import { maskEmail, usePrivacy } from '../composables/usePrivacy'

const {
  runtimes,
  loadingRuntimes,
  lifeLogs,
  keepaliveEnabled,
  lastPingAt,
  lastPingNote,
  pingingEndpoint,
  intervalMin,
  minCu,
  activeKeepaliveCount,
  loadRuntimes,
  pingRuntime,
  toggleKeepalive,
  clearLifeLogs
} = useColabWorkspace()

const { hideEmail } = usePrivacy()

function displayEmail(email: string) {
  return hideEmail.value ? maskEmail(email) : email
}

function formatPingTime(ts?: number) {
  if (!ts) return '尚未心跳'
  const d = new Date(ts)
  const p = (n: number) => String(n).padStart(2, '0')
  return `${p(d.getHours())}:${p(d.getMinutes())}:${p(d.getSeconds())}`
}

onMounted(() => {
  void loadRuntimes()
})
</script>

<template>
  <div class="life">
    <section class="panel">
      <header class="sec-head">
        <span class="sec-title mono">保活策略</span>
        <span v-if="activeKeepaliveCount > 0" class="live mono">
          运行中 · {{ activeKeepaliveCount }} 个实例
        </span>
        <span class="spacer" />
        <button
          v-if="isTauri"
          class="icon-btn sm-icon"
          title="刷新活跃实例"
          aria-label="刷新活跃实例"
          :disabled="loadingRuntimes"
          @click="loadRuntimes"
        >
          <AppIcon name="refresh-cw" :size="12" :class="{ spin: loadingRuntimes }" />
        </button>
      </header>

      <div class="cfg-row split">
        <div class="cfg-inline">
          <span class="cfg-label">心跳间隔</span>
          <div class="pill-group">
            <button
              v-for="m in [5, 10, 15] as const"
              :key="m"
              class="pill mono"
              :class="{ active: intervalMin === m }"
              @click="intervalMin = m"
            >
              {{ m }}m
            </button>
          </div>
        </div>

        <div class="cfg-inline">
          <span class="cfg-label">低余额自动停</span>
          <div class="pill-group">
            <button
              v-for="th in [0, 10, 20] as const"
              :key="th"
              class="pill mono"
              :class="{ active: minCu === th }"
              @click="minCu = th"
            >
              {{ th === 0 ? '关闭' : `< ${th} CU` }}
            </button>
          </div>
        </div>
      </div>
    </section>

    <section class="panel">
      <header class="sec-head">
        <span class="sec-title mono">选择保活实例</span>
        <span class="count mono">{{ runtimes.length }}</span>
        <span class="spacer" />
        <span class="hint">切换页面仍会在后台持续心跳</span>
      </header>

      <div v-if="runtimes.length" class="rt-list">
        <div
          v-for="rt in runtimes"
          :key="rt.endpoint"
          class="rt-card"
          :class="{ active: keepaliveEnabled[rt.endpoint] }"
        >
          <div class="rt-left">
            <div class="rt-top">
              <span class="rt-gpu mono">{{ rt.accelerator }}</span>
              <span v-if="rt.shape === 'high_ram'" class="tag mono">HIGH-RAM</span>
              <span class="rt-email mono">{{ displayEmail(rt.email) }}</span>
              <span class="rt-ep mono">{{ rt.endpoint }}</span>
            </div>
            <div class="rt-sub mono">
              <span>上次心跳: {{ formatPingTime(lastPingAt[rt.endpoint]) }}</span>
              <span v-if="lastPingNote[rt.endpoint]"> · {{ lastPingNote[rt.endpoint] }}</span>
            </div>
          </div>

          <div class="rt-actions">
            <button
              class="btn sm"
              :disabled="pingingEndpoint === rt.endpoint"
              @click="pingRuntime(rt)"
            >
              <AppIcon
                name="refresh-cw"
                :size="11"
                :class="{ spin: pingingEndpoint === rt.endpoint }"
              />
              立即心跳
            </button>
            <button
              class="btn sm"
              :class="keepaliveEnabled[rt.endpoint] ? 'danger' : 'solid'"
              @click="toggleKeepalive(rt)"
            >
              <AppIcon :name="keepaliveEnabled[rt.endpoint] ? 'x' : 'zap'" :size="11" />
              {{ keepaliveEnabled[rt.endpoint] ? '停止保活' : '开启保活' }}
            </button>
          </div>
        </div>
      </div>
      <div v-else class="rt-empty">
        {{ loadingRuntimes ? '正在拉取活跃实例…' : '暂无活跃实例，请先在 COMPUTE 页抢卡或点击右上角刷新' }}
      </div>
    </section>

    <section class="panel log-panel">
      <header class="sec-head">
        <span class="sec-title mono">保活日志</span>
        <span class="badge-note mono">自动持久化</span>
        <span class="spacer" />
        <button class="link-btn mono" @click="clearLifeLogs">清空</button>
      </header>
      <div class="log-box mono">
        <div v-for="item in lifeLogs" :key="item.id" class="log-line" :class="item.level">
          <span class="log-time">{{ item.time }}</span>
          <span class="log-msg">{{ item.text }}</span>
        </div>
        <div v-if="!lifeLogs.length" class="log-empty">暂无保活日志</div>
      </div>
    </section>
  </div>
</template>

<style scoped>
.life {
  flex: 1;
  min-height: 0;
  overflow-y: auto;
  display: flex;
  flex-direction: column;
  gap: 12px;
  padding: 12px;
  background: var(--sunken);
}

.panel {
  border: 1px solid var(--rule);
  background: var(--surface);
}

.sec-head {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 8px 10px;
  border-bottom: 1px solid var(--inner-rule);
}

.sec-title {
  font-size: 11px;
  font-weight: 700;
  letter-spacing: 0.04em;
}

.badge-note {
  padding: 1px 6px;
  border: 1px solid var(--inner-rule);
  font-size: 10px;
  color: var(--text-3);
}

.count {
  padding: 0 5px;
  border: 1px solid var(--rule);
  font-size: 10px;
  line-height: 15px;
}

.live {
  font-size: 11px;
  color: var(--current);
}

.hint {
  font-size: 11px;
  color: var(--text-3);
}

.spacer {
  flex: 1;
  min-width: 0;
}

.sm-icon {
  width: 24px;
  height: 24px;
}

.cfg-row.split {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 14px;
  padding: 10px;
}

.cfg-inline {
  display: flex;
  align-items: center;
  gap: 8px;
}

.cfg-label {
  font-size: 11px;
  color: var(--text-2);
}

.pill-group {
  display: flex;
  flex-wrap: wrap;
  gap: 6px;
}

.pill {
  height: 26px;
  padding: 0 9px;
  border: 1px solid var(--rule);
  background: var(--bg);
  color: var(--text-2);
  font-size: 11px;
  cursor: pointer;
}

.pill:hover {
  border-color: var(--text-2);
  color: var(--text);
}

.pill.active {
  border-color: var(--current);
  background: var(--raised);
  color: var(--current);
  font-weight: 700;
}

.rt-list {
  display: flex;
  flex-direction: column;
}

.rt-card {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  padding: 9px 10px;
  border-bottom: 1px solid var(--inner-rule);
}

.rt-card:last-child {
  border-bottom: none;
}

.rt-card.active {
  box-shadow: inset 2px 0 0 var(--current);
}

.rt-left {
  min-width: 0;
  display: flex;
  flex-direction: column;
  gap: 4px;
}

.rt-top {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 8px;
}

.rt-gpu {
  padding: 1px 6px;
  border: 1px solid var(--current);
  color: var(--current);
  font-size: 11px;
  font-weight: 700;
}

.tag {
  padding: 0 4px;
  border: 1px solid var(--inner-rule);
  font-size: 9px;
  line-height: 14px;
  color: var(--text-2);
}

.rt-email {
  font-size: 11px;
}

.rt-ep {
  font-size: 10px;
  color: var(--text-3);
}

.rt-sub {
  font-size: 10px;
  color: var(--text-3);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.rt-actions {
  flex: none;
  display: flex;
  align-items: center;
  gap: 6px;
}

.rt-empty {
  padding: 14px 10px;
  font-size: 11px;
  color: var(--text-3);
}

.btn.sm {
  height: 24px;
  padding: 0 8px;
  font-size: 11px;
}

.btn.danger {
  border-color: #e5534b;
  background: #e5534b;
  color: #fff;
}

.link-btn {
  border: none;
  background: transparent;
  color: var(--text-3);
  font-size: 11px;
  cursor: pointer;
}

.link-btn:hover {
  color: var(--text);
}

.log-box {
  max-height: 180px;
  overflow-y: auto;
  padding: 8px 10px;
  display: flex;
  flex-direction: column;
  gap: 4px;
  font-size: 11px;
  line-height: 1.5;
}

.log-line {
  display: flex;
  gap: 8px;
  color: var(--text-2);
}

.log-line.ok {
  color: var(--current);
}

.log-line.warn {
  color: #d29922;
}

.log-time {
  flex: none;
  color: var(--text-3);
}

.log-empty {
  color: var(--text-3);
}
</style>
