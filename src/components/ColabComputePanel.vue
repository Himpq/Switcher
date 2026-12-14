<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, reactive, ref, watch } from 'vue'
import AppIcon from './AppIcon.vue'
import type { Account, ColabRuntime } from '../types'
import { backend, isTauri } from '../services/backend'
import { useAccounts } from '../composables/useAccounts'
import { useColabWorkspace } from '../composables/useColabWorkspace'
import { maskEmail, usePrivacy } from '../composables/usePrivacy'
import { useToast } from '../composables/useToast'

const props = defineProps<{
  accounts: Account[]
}>()

const { refreshPlatform } = useAccounts()
const {
  runtimes,
  loadingRuntimes,
  computeLogs,
  loadRuntimes,
  appendComputeLog,
  clearComputeLogs
} = useColabWorkspace()
const { hideEmail } = usePrivacy()
const { push } = useToast()

type GpuTier = 'T4' | 'L4' | 'A100' | 'H100' | 'G4' | 'V5E1' | 'V6E1'
type MemoryShape = 'standard' | 'high_ram'

interface GpuOption {
  id: GpuTier
  label: string
  vram: string
  tier: string
}

const GPU_OPTIONS: GpuOption[] = [
  { id: 'T4', label: 'T4', vram: '16GB', tier: 'Free / Pro' },
  { id: 'L4', label: 'L4', vram: '24GB', tier: 'Pro' },
  { id: 'A100', label: 'A100', vram: '40/80GB', tier: 'Pro+' },
  { id: 'H100', label: 'H100', vram: '80GB', tier: 'Pro+' },
  { id: 'G4', label: 'G4', vram: '96GB', tier: 'Ultra' },
  { id: 'V5E1', label: 'TPU v5e', vram: 'v5e-1', tier: 'Pro' },
  { id: 'V6E1', label: 'TPU v6e', vram: 'v6e-1', tier: 'Pro+' }
]

const targetGpu = ref<GpuTier>('A100')
const shape = ref<MemoryShape>('high_ram')
const intervalSec = ref<number>(15)
const stopOnFirst = ref(true)
const selectedIds = reactive<Record<string, boolean>>({})

watch(
  () => props.accounts,
  (list) => {
    for (const acc of list) {
      if (selectedIds[acc.id] === undefined) {
        const balance = parseCu(acc)
        selectedIds[acc.id] = acc.status !== 'expired' && (balance === null || balance > 0)
      }
    }
  },
  { immediate: true }
)

function parseCu(acc: Account): number | null {
  const txt = acc.quotas[0]?.valueText ?? ''
  const m = txt.match(/([\d.]+)\s*CU/i)
  return m ? Number(m[1]) : null
}

function displayEmail(email: string) {
  return hideEmail.value ? maskEmail(email) : email
}

const candidateAccounts = computed(() =>
  props.accounts.filter((a) => selectedIds[a.id] && a.status !== 'expired')
)

const running = ref(false)
const releasingEndpoint = ref<string | null>(null)
const attemptCount = ref(0)

let rrIndex = 0
let loopToken = 0

function toggleAccount(id: string) {
  selectedIds[id] = !selectedIds[id]
}

function sleepAbortable(ms: number, token: number): Promise<boolean> {
  return new Promise((resolve) => {
    const step = 250
    let elapsed = 0
    const id = window.setInterval(() => {
      if (!running.value || loopToken !== token) {
        window.clearInterval(id)
        resolve(false)
        return
      }
      elapsed += step
      if (elapsed >= ms) {
        window.clearInterval(id)
        resolve(true)
      }
    }, step)
  })
}

async function runRealLoop(token: number) {
  const skipped = new Set<string>()

  while (running.value && loopToken === token) {
    const pool = candidateAccounts.value.filter((a) => !skipped.has(a.id))
    if (pool.length === 0) {
      appendComputeLog('warn', '调度账号池已无可尝试账号（均达上限或未勾选），自动停止')
      stopSniping(false)
      break
    }

    const acc = pool[rrIndex % pool.length]
    rrIndex++
    attemptCount.value++
    const email = displayEmail(acc.email)
    const highRam = shape.value === 'high_ram'

    try {
      const res = await backend.assignColabRuntime(acc.id, targetGpu.value, highRam)
      if (!running.value || loopToken !== token) break

      if (res.status === 'assigned' && res.runtime) {
        if (!runtimes.value.some((r) => r.endpoint === res.runtime!.endpoint)) {
          runtimes.value.unshift(res.runtime)
        }
        appendComputeLog('ok', `${email} ${res.message} (${res.runtime.endpoint})`)
        push(`已分配 ${res.runtime.accelerator} (${res.runtime.endpoint})`)
        void refreshPlatform('colab')
        if (stopOnFirst.value) {
          stopSniping(false)
          break
        }
      } else if (res.status === 'limit') {
        skipped.add(acc.id)
        appendComputeLog('warn', `${email} -> ${res.message}，本轮跳过该号`)
      } else if (res.status === 'busy') {
        appendComputeLog('warn', `${email} -> ${res.message}，${intervalSec.value}s 后继续`)
      } else {
        appendComputeLog('warn', `${email} -> ${res.message}`)
      }
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err)
      appendComputeLog('warn', `${email} 请求异常：${msg}`)
    }

    if (!running.value || loopToken !== token) break
    const ok = await sleepAbortable(intervalSec.value * 1000, token)
    if (!ok) break
  }
}

async function runDemoLoop(token: number) {
  while (running.value && loopToken === token) {
    const pool = candidateAccounts.value
    if (pool.length === 0) {
      stopSniping(false)
      break
    }
    const acc = pool[rrIndex % pool.length]
    rrIndex++
    attemptCount.value++
    const email = displayEmail(acc.email)

    if (attemptCount.value >= 2) {
      const rt: ColabRuntime = {
        accountId: acc.id,
        email: acc.email,
        endpoint: `m-s-${Math.random().toString(36).slice(2, 10)}`,
        accelerator: targetGpu.value,
        variant: targetGpu.value.startsWith('V') ? 'TPU' : 'GPU',
        shape: shape.value
      }
      runtimes.value.unshift(rt)
      appendComputeLog('ok', `[演示] ${email} 分配成功：${targetGpu.value}`)
      push(`已分配 ${targetGpu.value}（界面演示）`)
      if (stopOnFirst.value) {
        stopSniping(false)
        break
      }
    } else {
      appendComputeLog('warn', `[演示] ${email} 尝试 ${targetGpu.value} -> 503 暂无可用资源`)
    }

    const ok = await sleepAbortable(2500, token)
    if (!ok) break
  }
}

function startSniping() {
  if (running.value) {
    stopSniping(true)
    return
  }
  if (candidateAccounts.value.length === 0) {
    push('请至少勾选一个可用 Colab 账号')
    return
  }
  running.value = true
  attemptCount.value = 0
  rrIndex = 0
  loopToken++
  const token = loopToken

  appendComputeLog(
    'info',
    `开始轮询 ${targetGpu.value}（${shape.value === 'high_ram' ? 'High-RAM' : '标准内存'}），账号池 ${candidateAccounts.value.length} 个，间隔 ${intervalSec.value}s`
  )

  if (isTauri) {
    void runRealLoop(token)
  } else {
    void runDemoLoop(token)
  }
}

function stopSniping(logStop: boolean) {
  running.value = false
  loopToken++
  if (logStop) {
    appendComputeLog('info', '已手动停止抢卡')
  }
}

async function releaseRuntime(rt: ColabRuntime) {
  if (releasingEndpoint.value) return
  if (!isTauri) {
    runtimes.value = runtimes.value.filter((r) => r.endpoint !== rt.endpoint)
    appendComputeLog('info', `[演示] 已释放 ${displayEmail(rt.email)} 的 ${rt.accelerator} 实例`)
    push(`已释放 ${rt.accelerator} 实例`)
    return
  }

  releasingEndpoint.value = rt.endpoint
  try {
    await backend.unassignColabRuntime(rt.accountId, rt.endpoint)
    runtimes.value = runtimes.value.filter((r) => r.endpoint !== rt.endpoint)
    appendComputeLog('info', `已释放 ${displayEmail(rt.email)} 的 ${rt.accelerator} (${rt.endpoint})`)
    push(`已释放 ${rt.accelerator} 实例`)
    void refreshPlatform('colab')
  } catch (err) {
    const msg = err instanceof Error ? err.message : String(err)
    appendComputeLog('warn', `释放失败 (${rt.endpoint})：${msg}`)
    push(`释放失败：${msg}`)
  } finally {
    releasingEndpoint.value = null
  }
}

function copySshHint() {
  const cmd = 'colab ssh'
  navigator.clipboard?.writeText(cmd).catch(() => {})
  push('已复制：colab ssh（请先切换到对应账号后在终端执行）')
}

onMounted(() => {
  void loadRuntimes()
})

onBeforeUnmount(() => {
  stopSniping(false)
})
</script>

<template>
  <div class="compute">
    <section class="panel">
      <header class="sec-head">
        <span class="sec-title mono">抢卡策略</span>
        <span class="spacer" />
        <button class="btn" :class="running ? 'danger' : 'solid'" @click="startSniping">
          <AppIcon :name="running ? 'x' : 'zap'" :size="12" />
          {{ running ? '停止抢卡' : '开始抢卡' }}
        </button>
      </header>

      <div class="cfg-grid">
        <div class="cfg-row">
          <span class="cfg-label">目标卡型</span>
          <div class="pill-group">
            <button
              v-for="opt in GPU_OPTIONS"
              :key="opt.id"
              class="pill mono"
              :class="{ active: targetGpu === opt.id }"
              :disabled="running"
              :title="`${opt.vram} · ${opt.tier}`"
              @click="targetGpu = opt.id"
            >
              <span>{{ opt.label }}</span>
              <span class="pill-sub">{{ opt.vram }}</span>
            </button>
          </div>
        </div>

        <div class="cfg-row split">
          <div class="cfg-inline">
            <span class="cfg-label">内存规格</span>
            <div class="pill-group">
              <button
                class="pill"
                :class="{ active: shape === 'standard' }"
                :disabled="running"
                @click="shape = 'standard'"
              >
                标准
              </button>
              <button
                class="pill"
                :class="{ active: shape === 'high_ram' }"
                :disabled="running"
                @click="shape = 'high_ram'"
              >
                High-RAM
              </button>
            </div>
          </div>

          <div class="cfg-inline">
            <span class="cfg-label">轮询退避</span>
            <div class="pill-group">
              <button
                v-for="sec in [8, 15, 30]"
                :key="sec"
                class="pill mono"
                :class="{ active: intervalSec === sec }"
                :disabled="running"
                @click="intervalSec = sec"
              >
                {{ sec }}s
              </button>
            </div>
          </div>

          <label class="chk">
            <input v-model="stopOnFirst" type="checkbox" :disabled="running" />
            <span>抢到 1 张即停</span>
          </label>
        </div>

        <div class="cfg-row">
          <span class="cfg-label">调度账号池 ({{ candidateAccounts.length }}/{{ accounts.length }})</span>
          <div v-if="accounts.length" class="pool">
            <button
              v-for="acc in accounts"
              :key="acc.id"
              class="pool-chip mono"
              :class="{
                on: selectedIds[acc.id] && acc.status !== 'expired',
                dead: acc.status === 'expired'
              }"
              :disabled="running || acc.status === 'expired'"
              @click="toggleAccount(acc.id)"
            >
              <span class="dot" />
              <span class="chip-email">{{ displayEmail(acc.email) }}</span>
              <span class="chip-plan">{{ acc.plan }}</span>
              <span v-if="parseCu(acc) !== null" class="chip-cu">{{ parseCu(acc)?.toFixed(1) }} CU</span>
            </button>
          </div>
          <div v-else class="pool-empty">请先在 COLAB 页添加账号</div>
        </div>
      </div>
    </section>

    <section class="panel">
      <header class="sec-head">
        <span class="sec-title mono">活跃实例</span>
        <span class="count mono">{{ runtimes.length }}</span>
        <span class="spacer" />
        <span v-if="running" class="live mono">轮询中 · 第 {{ attemptCount }} 次</span>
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

      <div v-if="runtimes.length" class="rt-list">
        <div v-for="rt in runtimes" :key="rt.endpoint" class="rt-card">
          <div class="rt-main">
            <span class="rt-gpu mono">{{ rt.accelerator }}</span>
            <span v-if="rt.shape === 'high_ram'" class="tag mono">HIGH-RAM</span>
            <span class="rt-email mono">{{ displayEmail(rt.email) }}</span>
            <span class="rt-meta mono">{{ rt.variant }} · {{ rt.endpoint }}</span>
          </div>
          <div class="rt-actions">
            <button class="btn sm" @click="copySshHint">
              <AppIcon name="copy" :size="11" />SSH
            </button>
            <button
              class="btn sm danger-outline"
              :disabled="releasingEndpoint === rt.endpoint"
              @click="releaseRuntime(rt)"
            >
              <AppIcon
                :name="releasingEndpoint === rt.endpoint ? 'refresh-cw' : 'x'"
                :size="11"
                :class="{ spin: releasingEndpoint === rt.endpoint }"
              />
              {{ releasingEndpoint === rt.endpoint ? '释放中' : '释放' }}
            </button>
          </div>
        </div>
      </div>
      <div v-else class="rt-empty">
        {{ loadingRuntimes ? '正在查询活跃实例…' : '暂无活跃 GPU/TPU 实例' }}
      </div>
    </section>

    <section class="panel log-panel">
      <header class="sec-head">
        <span class="sec-title mono">调度日志</span>
        <span class="spacer" />
        <button class="link-btn mono" @click="clearComputeLogs">清空</button>
      </header>
      <div class="log-box mono">
        <div v-for="item in computeLogs" :key="item.id" class="log-line" :class="item.level">
          <span class="log-time">{{ item.time }}</span>
          <span class="log-msg">{{ item.text }}</span>
        </div>
        <div v-if="!computeLogs.length" class="log-empty">暂无日志</div>
      </div>
    </section>
  </div>
</template>

<style scoped>
.compute {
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

.spacer {
  flex: 1;
  min-width: 0;
}

.sm-icon {
  width: 24px;
  height: 24px;
}

.cfg-grid {
  display: flex;
  flex-direction: column;
  gap: 10px;
  padding: 10px;
}

.cfg-row {
  display: flex;
  flex-direction: column;
  gap: 6px;
}

.cfg-row.split {
  flex-direction: row;
  flex-wrap: wrap;
  align-items: center;
  gap: 14px;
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
  display: inline-flex;
  align-items: center;
  gap: 5px;
  height: 26px;
  padding: 0 9px;
  border: 1px solid var(--rule);
  background: var(--bg);
  color: var(--text-2);
  font-size: 11px;
  cursor: pointer;
}

.pill:hover:not(:disabled) {
  border-color: var(--text-2);
  color: var(--text);
}

.pill.active {
  border-color: var(--current);
  background: var(--raised);
  color: var(--current);
  font-weight: 700;
}

.pill:disabled {
  opacity: 0.6;
  cursor: not-allowed;
}

.pill-sub {
  font-size: 9px;
  color: var(--text-3);
}

.chk {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  font-size: 11px;
  color: var(--text-2);
  cursor: pointer;
}

.pool {
  display: flex;
  flex-wrap: wrap;
  gap: 6px;
}

.pool-chip {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  height: 26px;
  padding: 0 8px;
  border: 1px solid var(--rule);
  background: var(--bg);
  color: var(--text-2);
  font-size: 11px;
  cursor: pointer;
}

.pool-chip .dot {
  width: 6px;
  height: 6px;
  border-radius: 50%;
  background: var(--text-3);
}

.pool-chip.on {
  border-color: var(--current);
  color: var(--text);
}

.pool-chip.on .dot {
  background: var(--current);
}

.pool-chip.dead {
  opacity: 0.45;
  cursor: not-allowed;
}

.chip-email {
  max-width: 160px;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.chip-plan,
.chip-cu {
  font-size: 10px;
  color: var(--text-3);
}

.pool-empty,
.rt-empty {
  padding: 14px 10px;
  font-size: 11px;
  color: var(--text-3);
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
  padding: 8px 10px;
  border-bottom: 1px solid var(--inner-rule);
}

.rt-card:last-child {
  border-bottom: none;
}

.rt-main {
  min-width: 0;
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

.rt-meta {
  font-size: 11px;
  color: var(--text-3);
}

.rt-actions {
  flex: none;
  display: flex;
  align-items: center;
  gap: 6px;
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

.btn.danger-outline:hover {
  border-color: #e5534b;
  color: #e5534b;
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
  max-height: 130px;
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
