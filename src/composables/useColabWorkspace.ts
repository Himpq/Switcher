import { computed, reactive, ref, watch } from 'vue'
import type { ColabRuntime } from '../types'
import { backend, isTauri } from '../services/backend'
import { useToast } from './useToast'

export interface ColabLogEntry {
  id: number
  time: string
  level: 'info' | 'warn' | 'ok'
  text: string
}

const COMPUTE_LOGS_KEY = 'switcher-colab-compute-logs'
const LIFE_LOGS_KEY = 'switcher-colab-life-logs'
const LIFE_CFG_KEY = 'switcher-colab-life-cfg'
const MAX_LOGS = 100

function nowStamp() {
  const d = new Date()
  const p = (n: number) => String(n).padStart(2, '0')
  return `${p(d.getMonth() + 1)}-${p(d.getDate())} ${p(d.getHours())}:${p(d.getMinutes())}:${p(d.getSeconds())}`
}

function loadLogs(key: string, fallbackText: string): ColabLogEntry[] {
  try {
    const raw = localStorage.getItem(key)
    if (raw) {
      const parsed = JSON.parse(raw)
      if (Array.isArray(parsed)) return parsed.slice(0, MAX_LOGS)
    }
  } catch {
    /* ignore */
  }
  return [
    {
      id: Date.now(),
      time: nowStamp(),
      level: 'info',
      text: fallbackText
    }
  ]
}

function saveLogs(key: string, list: ColabLogEntry[]) {
  try {
    localStorage.setItem(key, JSON.stringify(list.slice(0, MAX_LOGS)))
  } catch {
    /* ignore */
  }
}

interface LifeConfig {
  intervalMin: 5 | 10 | 15
  minCu: 0 | 10 | 20
}

function loadLifeCfg(): LifeConfig {
  try {
    const raw = localStorage.getItem(LIFE_CFG_KEY)
    if (raw) {
      const p = JSON.parse(raw) as Partial<LifeConfig>
      return {
        intervalMin: p.intervalMin === 5 || p.intervalMin === 15 ? p.intervalMin : 10,
        minCu: p.minCu === 0 || p.minCu === 20 ? p.minCu : 10
      }
    }
  } catch {
    /* ignore */
  }
  return { intervalMin: 10, minCu: 10 }
}

const initialCfg = loadLifeCfg()
const runtimes = ref<ColabRuntime[]>([])
const loadingRuntimes = ref(false)
const computeLogs = ref<ColabLogEntry[]>(
  loadLogs(
    COMPUTE_LOGS_KEY,
    isTauri
      ? '就绪：选择目标卡型与账号池后点击「开始抢卡」即可向 Colab 申请实例。'
      : '演示模式：选择目标卡型与账号池后可预览抢卡流程。'
  )
)
const lifeLogs = ref<ColabLogEntry[]>(
  loadLogs(
    LIFE_LOGS_KEY,
    '就绪：勾选需要维持占用的实例后开启保活（支持后台持续心跳与低余额自动停止）。'
  )
)

const keepaliveEnabled = reactive<Record<string, boolean>>({})
const lastPingAt = reactive<Record<string, number>>({})
const lastPingNote = reactive<Record<string, string>>({})
const pingingEndpoint = ref<string | null>(null)
const intervalMin = ref<5 | 10 | 15>(initialCfg.intervalMin)
const minCu = ref<0 | 10 | 20>(initialCfg.minCu)

let logSeq = Date.now()
let tickerStarted = false

watch(
  computeLogs,
  (list) => saveLogs(COMPUTE_LOGS_KEY, list),
  { deep: true }
)

watch(
  lifeLogs,
  (list) => saveLogs(LIFE_LOGS_KEY, list),
  { deep: true }
)

watch([intervalMin, minCu], () => {
  try {
    localStorage.setItem(
      LIFE_CFG_KEY,
      JSON.stringify({ intervalMin: intervalMin.value, minCu: minCu.value })
    )
  } catch {
    /* ignore */
  }
})

function appendComputeLog(level: ColabLogEntry['level'], text: string) {
  computeLogs.value.unshift({ id: ++logSeq, time: nowStamp(), level, text })
  if (computeLogs.value.length > MAX_LOGS) computeLogs.value.pop()
}

function appendLifeLog(level: ColabLogEntry['level'], text: string) {
  lifeLogs.value.unshift({ id: ++logSeq, time: nowStamp(), level, text })
  if (lifeLogs.value.length > MAX_LOGS) lifeLogs.value.pop()
}

export function useColabWorkspace() {
  const { push } = useToast()

  const activeKeepaliveCount = computed(
    () => runtimes.value.filter((r) => keepaliveEnabled[r.endpoint]).length
  )

  async function loadRuntimes() {
    if (!isTauri || loadingRuntimes.value) return
    loadingRuntimes.value = true
    try {
      const list = await backend.listColabRuntimes()
      runtimes.value = list
      const aliveSet = new Set(list.map((r) => r.endpoint))
      for (const ep of Object.keys(keepaliveEnabled)) {
        if (keepaliveEnabled[ep] && !aliveSet.has(ep)) {
          keepaliveEnabled[ep] = false
          appendLifeLog('warn', `实例 ${ep} 已不在活跃列表，自动关闭保活`)
        }
      }
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err)
      appendComputeLog('warn', `拉取活跃实例失败：${msg}`)
    } finally {
      loadingRuntimes.value = false
    }
  }

  async function pingRuntime(rt: ColabRuntime) {
    if (pingingEndpoint.value === rt.endpoint) return
    pingingEndpoint.value = rt.endpoint
    try {
      if (!isTauri) {
        lastPingAt[rt.endpoint] = Date.now()
        lastPingNote[rt.endpoint] = '心跳成功（演示）'
        appendLifeLog('ok', `[演示] ${rt.email} (${rt.accelerator}) 心跳成功`)
        return
      }
      const res = await backend.keepaliveColabRuntime(rt.accountId, rt.endpoint)
      lastPingAt[rt.endpoint] = Date.now()
      lastPingNote[rt.endpoint] = res.message

      if (!res.alive) {
        keepaliveEnabled[rt.endpoint] = false
        runtimes.value = runtimes.value.filter((r) => r.endpoint !== rt.endpoint)
        appendLifeLog('warn', `${rt.email} (${rt.accelerator}) -> ${res.message}，已停止保活`)
        push(`${rt.accelerator} 实例已回收`)
        return
      }

      if (minCu.value > 0 && res.balance !== undefined && res.balance < minCu.value) {
        keepaliveEnabled[rt.endpoint] = false
        appendLifeLog(
          'warn',
          `${rt.email} 余额 ${res.balance.toFixed(2)} CU 低于保护阈值 ${minCu.value} CU，已自动停止保活`
        )
        push(`${rt.email} CU 低于 ${minCu.value}，已暂停保活`)
        return
      }

      appendLifeLog('ok', `${rt.email} (${rt.accelerator}) -> ${res.message}`)
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err)
      lastPingNote[rt.endpoint] = `失败：${msg}`
      appendLifeLog('warn', `${rt.email} (${rt.accelerator}) 心跳异常：${msg}`)
    } finally {
      pingingEndpoint.value = null
    }
  }

  function toggleKeepalive(rt: ColabRuntime) {
    const next = !keepaliveEnabled[rt.endpoint]
    keepaliveEnabled[rt.endpoint] = next
    if (next) {
      appendLifeLog('info', `已开启 ${rt.email} (${rt.accelerator} · ${rt.endpoint}) 自动保活（每 ${intervalMin.value}m）`)
      void pingRuntime(rt)
    } else {
      appendLifeLog('info', `已停止 ${rt.email} (${rt.accelerator}) 自动保活`)
    }
  }

  if (!tickerStarted) {
    tickerStarted = true
    window.setInterval(() => {
      const now = Date.now()
      const intervalMs = intervalMin.value * 60_000
      for (const rt of runtimes.value) {
        if (!keepaliveEnabled[rt.endpoint]) continue
        const last = lastPingAt[rt.endpoint] ?? 0
        if (now - last >= intervalMs) {
          void pingRuntime(rt)
        }
      }
    }, 15_000)
  }

  return {
    runtimes,
    loadingRuntimes,
    computeLogs,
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
    appendComputeLog,
    appendLifeLog,
    clearComputeLogs: () => {
      computeLogs.value = []
    },
    clearLifeLogs: () => {
      lifeLogs.value = []
    }
  }
}
