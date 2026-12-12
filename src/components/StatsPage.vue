<script setup lang="ts">
import { computed, onMounted, ref, watch } from 'vue'
import AppIcon from './AppIcon.vue'
import { backend, isTauri } from '../services/backend'
import type { DailyStats, ModelStats, TokenStatsResponse } from '../types'
import { useToast } from '../composables/useToast'

const emit = defineEmits<{ (e: 'close'): void }>()

const { push } = useToast()

type RangeDays = 1 | 7 | 30
type PlatformFilter = 'all' | 'codex' | 'antigravity'

const days = ref<RangeDays>(7)
const filter = ref<PlatformFilter>('all')
const loading = ref(false)
const data = ref<TokenStatsResponse | null>(null)
const hoverDate = ref<string | null>(null)

function buildDemo(range: RangeDays): TokenStatsResponse {
  const now = new Date()
  const daily: DailyStats[] = []
  for (let i = range - 1; i >= 0; i--) {
    const d = new Date(now.getTime() - i * 86_400_000)
    const ds = `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, '0')}-${String(d.getDate()).padStart(2, '0')}`
    const codexTokens = 4_200_000 + ((i * 713) % 3_100_000)
    const antigravityTokens = 2_800_000 + ((i * 521) % 2_400_000)
    const codexCostUsd = Number(((codexTokens * 0.45) / 1_000_000).toFixed(2))
    const antigravityCostUsd = Number(((antigravityTokens * 0.6) / 1_000_000).toFixed(2))
    const codexTurns = 16 + (i % 11)
    const antigravityTurns = 12 + (i % 8)
    daily.push({
      date: ds,
      codexTokens,
      antigravityTokens,
      totalTokens: codexTokens + antigravityTokens,
      codexCostUsd,
      antigravityCostUsd,
      costUsd: Number((codexCostUsd + antigravityCostUsd).toFixed(2)),
      codexTurns,
      antigravityTurns,
      turns: codexTurns + antigravityTurns
    })
  }
  const byModel: ModelStats[] = [
    {
      platform: 'codex',
      modelId: 'gpt-6.3-astra',
      modelName: 'GPT 6.3 Astra',
      inputTokens: 1_240_000,
      outputTokens: 320_000,
      thinkingTokens: 180_000,
      cacheReadTokens: 28_500_000,
      cacheWriteTokens: 0,
      totalTokens: 30_240_000,
      costUsd: 14.16,
      turns: 142
    },
    {
      platform: 'antigravity',
      modelId: 'gemini-4-hydrogen',
      modelName: 'Gemini 4 Hydrogen',
      inputTokens: 980_000,
      outputTokens: 290_000,
      thinkingTokens: 410_000,
      cacheReadTokens: 18_200_000,
      cacheWriteTokens: 0,
      totalTokens: 19_880_000,
      costUsd: 8.08,
      turns: 96
    }
  ]
  return {
    days: range,
    totals: {
      inputTokens: 2_220_000,
      outputTokens: 610_000,
      thinkingTokens: 590_000,
      cacheReadTokens: 46_700_000,
      cacheWriteTokens: 0,
      totalTokens: 50_120_000,
      costUsd: 22.24,
      cacheSavingsUsd: 103.5,
      turns: 238
    },
    byPlatform: [
      { ...byModel[0], platform: 'codex', label: 'Codex', cacheSavingsUsd: 62.1 },
      { ...byModel[1], platform: 'antigravity', label: 'Antigravity', cacheSavingsUsd: 41.4 }
    ],
    daily,
    byModel,
    scannedAt: Date.now(),
    cacheHits: 12,
    parsedFiles: 3,
    durationMs: 18
  }
}

async function load(forceRefresh = false) {
  if (loading.value) return
  loading.value = true
  try {
    if (!isTauri) {
      data.value = buildDemo(days.value)
      return
    }
    data.value = await backend.getTokenStats(days.value, forceRefresh)
  } catch (e) {
    push(`读取统计失败：${e instanceof Error ? e.message : String(e)}`)
  } finally {
    loading.value = false
  }
}

watch(days, () => {
  hoverDate.value = null
  void load(false)
})

onMounted(() => void load(false))

const filteredTotals = computed(() => {
  const res = data.value
  if (!res) {
    return {
      inputTokens: 0,
      outputTokens: 0,
      thinkingTokens: 0,
      cacheReadTokens: 0,
      cacheWriteTokens: 0,
      totalTokens: 0,
      costUsd: 0,
      cacheSavingsUsd: 0,
      turns: 0
    }
  }
  if (filter.value === 'all') return res.totals
  return (
    res.byPlatform.find((p) => p.platform === filter.value) ?? {
      inputTokens: 0,
      outputTokens: 0,
      thinkingTokens: 0,
      cacheReadTokens: 0,
      cacheWriteTokens: 0,
      totalTokens: 0,
      costUsd: 0,
      cacheSavingsUsd: 0,
      turns: 0
    }
  )
})

const filteredModels = computed(() => {
  const list = data.value?.byModel ?? []
  if (filter.value === 'all') return list
  return list.filter((m) => m.platform === filter.value)
})

const cacheHitRate = computed(() => {
  const t = filteredTotals.value
  const denom = t.inputTokens + t.cacheReadTokens
  if (denom <= 0) return '0%'
  return `${Math.round((t.cacheReadTokens / denom) * 100)}%`
})

const maxDailyTokens = computed(() => {
  const rows = data.value?.daily ?? []
  let max = 0
  for (const r of rows) {
    const val =
      filter.value === 'codex'
        ? r.codexTokens
        : filter.value === 'antigravity'
          ? r.antigravityTokens
          : r.totalTokens
    if (val > max) max = val
  }
  return max || 1
})

const activeDay = computed(() => {
  const rows = data.value?.daily ?? []
  if (!rows.length) return null
  if (hoverDate.value) return rows.find((r) => r.date === hoverDate.value) ?? null
  return rows[rows.length - 1]
})

function fmtTok(n: number): string {
  if (n >= 1_000_000_000) return `${(n / 1_000_000_000).toFixed(2)}B`
  if (n >= 1_000_000) return `${(n / 1_000_000).toFixed(2)}M`
  if (n >= 1_000) return `${(n / 1_000).toFixed(1)}K`
  return String(n)
}

function fmtUsd(n: number): string {
  if (n >= 100) return `$${n.toFixed(1)}`
  return `$${n.toFixed(2)}`
}

function dayTokens(d: DailyStats): number {
  if (filter.value === 'codex') return d.codexTokens
  if (filter.value === 'antigravity') return d.antigravityTokens
  return d.totalTokens
}

function dayCost(d: DailyStats): number {
  if (filter.value === 'codex') return d.codexCostUsd
  if (filter.value === 'antigravity') return d.antigravityCostUsd
  return d.costUsd
}

function dayTurns(d: DailyStats): number {
  if (filter.value === 'codex') return d.codexTurns
  if (filter.value === 'antigravity') return d.antigravityTurns
  return d.turns
}

function barHeightPct(part: number): string {
  if (part <= 0) return '0%'
  return `${Math.max(2, Math.round((part / maxDailyTokens.value) * 100))}%`
}

function modelSharePct(m: ModelStats): string {
  const total = filteredTotals.value.totalTokens
  if (total <= 0) return '0%'
  return `${Math.max(1, Math.round((m.totalTokens / total) * 100))}%`
}
</script>

<template>
  <div class="page">
    <header class="head">
      <h1 class="mono">TOKEN 统计</h1>
      <div class="seg" role="group" aria-label="时间范围">
        <button
          v-for="opt in [
            { v: 1 as RangeDays, l: '今日' },
            { v: 7 as RangeDays, l: '7 天' },
            { v: 30 as RangeDays, l: '30 天' }
          ]"
          :key="opt.v"
          class="seg-btn"
          :class="{ on: days === opt.v }"
          @click="days = opt.v"
        >
          {{ opt.l }}
        </button>
      </div>
      <div class="seg" role="group" aria-label="平台筛选">
        <button
          v-for="opt in [
            { v: 'all' as PlatformFilter, l: '全部' },
            { v: 'codex' as PlatformFilter, l: 'Codex' },
            { v: 'antigravity' as PlatformFilter, l: 'Antigravity' }
          ]"
          :key="opt.v"
          class="seg-btn"
          :class="{ on: filter === opt.v }"
          @click="filter = opt.v"
        >
          {{ opt.l }}
        </button>
      </div>
      <span class="spacer" />
      <button
        class="icon-btn"
        title="强制重扫本地日志"
        aria-label="强制重扫本地日志"
        :disabled="loading"
        @click="load(true)"
      >
        <AppIcon name="refresh-cw" :size="13" :class="{ spin: loading }" />
      </button>
      <button class="icon-btn" title="返回账号页" aria-label="关闭" @click="emit('close')">
        <AppIcon name="x" :size="14" />
      </button>
    </header>

    <div class="body">
      <section class="kpis">
        <article class="kpi">
          <div class="k-label">总 TOKENS</div>
          <div class="k-val mono">{{ fmtTok(filteredTotals.totalTokens) }}</div>
          <div class="k-sub mono">
            入 {{ fmtTok(filteredTotals.inputTokens) }} · 出
            {{ fmtTok(filteredTotals.outputTokens + filteredTotals.thinkingTokens) }}
          </div>
        </article>
        <article class="kpi">
          <div class="k-label">参考费用</div>
          <div class="k-val mono">{{ fmtUsd(filteredTotals.costUsd) }}</div>
          <div class="k-sub mono">缓存省 {{ fmtUsd(filteredTotals.cacheSavingsUsd) }}</div>
        </article>
        <article class="kpi">
          <div class="k-label">缓存命中</div>
          <div class="k-val mono">{{ cacheHitRate }}</div>
          <div class="k-sub mono">读 {{ fmtTok(filteredTotals.cacheReadTokens) }}</div>
        </article>
        <article class="kpi">
          <div class="k-label">对话轮次</div>
          <div class="k-val mono">{{ filteredTotals.turns }}</div>
          <div class="k-sub mono">
            Codex {{ fmtTok(data?.byPlatform[0]?.totalTokens ?? 0) }} · AG
            {{ fmtTok(data?.byPlatform[1]?.totalTokens ?? 0) }}
          </div>
        </article>
      </section>

      <section class="panel">
        <header class="p-head">
          <span class="p-title">每日趋势</span>
          <div class="legend">
            <span v-if="filter !== 'antigravity'" class="leg"><i class="dot codex" />Codex</span>
            <span v-if="filter !== 'codex'" class="leg"><i class="dot ag" />Antigravity</span>
          </div>
          <span v-if="activeDay" class="p-meta mono">
            {{ activeDay.date }} · {{ fmtTok(dayTokens(activeDay)) }} ·
            {{ fmtUsd(dayCost(activeDay)) }} · {{ dayTurns(activeDay) }} 轮
          </span>
        </header>

        <div v-if="data?.daily.length" class="chart">
          <div
            v-for="d in data.daily"
            :key="d.date"
            class="col"
            :class="{ hot: activeDay?.date === d.date }"
            @mouseenter="hoverDate = d.date"
            @mouseleave="hoverDate = null"
          >
            <div class="stack">
              <div
                v-if="filter !== 'codex' && d.antigravityTokens > 0"
                class="bar ag"
                :style="{ height: barHeightPct(d.antigravityTokens) }"
              />
              <div
                v-if="filter !== 'antigravity' && d.codexTokens > 0"
                class="bar codex"
                :style="{ height: barHeightPct(d.codexTokens) }"
              />
            </div>
            <span class="xlabel mono">{{ days <= 7 ? d.date.slice(5) : d.date.slice(8) }}</span>
          </div>
        </div>
        <div v-else class="empty-box">{{ loading ? '正在扫描本地日志…' : '暂无可用数据' }}</div>
      </section>

      <section class="panel">
        <header class="p-head">
          <span class="p-title">模型明细</span>
          <span class="p-meta mono">{{ filteredModels.length }} 个模型</span>
        </header>

        <div v-if="filteredModels.length" class="table-wrap">
          <table class="tbl">
            <thead>
              <tr>
                <th>模型</th>
                <th>平台</th>
                <th class="num">输入</th>
                <th class="num">输出+思考</th>
                <th class="num">缓存读</th>
                <th class="num">总计</th>
                <th class="num">参考费用</th>
              </tr>
            </thead>
            <tbody>
              <tr v-for="m in filteredModels" :key="`${m.platform}-${m.modelId}`">
                <td>
                  <div class="m-name">{{ m.modelName }}</div>
                  <div class="m-bar"><i :class="m.platform" :style="{ width: modelSharePct(m) }" /></div>
                </td>
                <td class="mono tag-cell">{{ m.platform === 'codex' ? 'Codex' : 'AG' }}</td>
                <td class="num mono">{{ fmtTok(m.inputTokens) }}</td>
                <td class="num mono">{{ fmtTok(m.outputTokens + m.thinkingTokens) }}</td>
                <td class="num mono">{{ fmtTok(m.cacheReadTokens) }}</td>
                <td class="num mono strong">{{ fmtTok(m.totalTokens) }}</td>
                <td class="num mono">{{ fmtUsd(m.costUsd) }}</td>
              </tr>
            </tbody>
          </table>
        </div>
        <div v-else class="empty-box">
          {{ loading ? '正在读取近 ' + days + ' 天数据…' : '当前时间范围内没有记录' }}
        </div>
      </section>
    </div>

    <footer class="foot mono">
      <span v-if="data">
        耗时 {{ data.durationMs }}ms · 缓存命中 {{ data.cacheHits }} / 新扫 {{ data.parsedFiles }} 个文件
      </span>
      <span v-else>就绪</span>
      <span class="spacer" />
      <span>按公开 API 单价估算，非真实账单</span>
    </footer>
  </div>
</template>

<style scoped>
.page {
  display: flex;
  flex-direction: column;
  height: 100%;
  min-width: 0;
  background: var(--bg);
}

.head {
  flex: none;
  display: flex;
  align-items: center;
  gap: 8px;
  height: 44px;
  padding: 0 12px;
  border-bottom: 1px solid var(--rule);
}

h1 {
  margin: 0;
  font-size: 16px;
  font-weight: 800;
  letter-spacing: 0.02em;
  white-space: nowrap;
}

.seg {
  display: inline-flex;
  border: 1px solid var(--rule);
}

.seg-btn {
  height: 24px;
  padding: 0 8px;
  font-size: 11px;
  color: var(--text-2);
  border-right: 1px solid var(--rule);
}

.seg-btn:last-child {
  border-right: 0;
}

.seg-btn:hover {
  background: var(--fill);
  color: var(--fg);
}

.seg-btn.on {
  background: var(--accent);
  color: var(--accent-fg);
}

.spacer {
  flex: 1;
  min-width: 0;
}

.body {
  flex: 1;
  min-height: 0;
  overflow-y: auto;
  padding: 12px;
  display: flex;
  flex-direction: column;
  gap: 12px;
  background: var(--sunken);
}

.kpis {
  display: grid;
  grid-template-columns: repeat(4, minmax(0, 1fr));
  gap: 10px;
}

@media (max-width: 640px) {
  .kpis {
    grid-template-columns: repeat(2, minmax(0, 1fr));
  }
}

.kpi {
  padding: 10px 12px;
  border: 1px solid var(--rule);
  background: var(--surface);
  display: flex;
  flex-direction: column;
  gap: 3px;
}

.k-label {
  font-size: 10px;
  color: var(--text-3);
  letter-spacing: 0.04em;
}

.k-val {
  font-size: 20px;
  font-weight: 800;
  line-height: 1.15;
}

.k-sub {
  font-size: 10px;
  color: var(--text-2);
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}

.panel {
  border: 1px solid var(--rule);
  background: var(--surface);
  display: flex;
  flex-direction: column;
}

.p-head {
  display: flex;
  align-items: center;
  gap: 10px;
  padding: 8px 12px;
  border-bottom: 1px solid var(--inner-rule);
}

.p-title {
  font-size: 12px;
  font-weight: 700;
}

.legend {
  display: flex;
  align-items: center;
  gap: 10px;
  font-size: 11px;
  color: var(--text-2);
}

.leg {
  display: inline-flex;
  align-items: center;
  gap: 5px;
}

.dot {
  display: inline-block;
  width: 8px;
  height: 8px;
}

.dot.codex,
.bar.codex,
.m-bar i.codex {
  background: var(--lv-high);
}

.dot.ag,
.bar.ag,
.m-bar i.antigravity {
  background: var(--current);
}

.p-meta {
  margin-left: auto;
  font-size: 11px;
  color: var(--text-2);
}

.chart {
  display: flex;
  align-items: flex-end;
  gap: 4px;
  height: 126px;
  padding: 12px 12px 8px;
}

.col {
  flex: 1;
  min-width: 0;
  height: 100%;
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 4px;
  cursor: default;
}

.stack {
  flex: 1;
  width: 100%;
  overflow: hidden;
  display: flex;
  flex-direction: column;
  justify-content: flex-end;
  gap: 1px;
  padding: 0 1px;
}

.col.hot .stack {
  background: var(--fill);
}

.bar {
  width: 100%;
  min-height: 2px;
  transition: opacity 0.12s;
}

.xlabel {
  font-size: 9px;
  color: var(--text-3);
  line-height: 1;
}

.table-wrap {
  overflow-x: auto;
}

.tbl {
  width: 100%;
  border-collapse: collapse;
  font-size: 11px;
}

.tbl th,
.tbl td {
  padding: 7px 10px;
  border-bottom: 1px solid var(--inner-rule);
  text-align: left;
  white-space: nowrap;
}

.tbl th {
  font-size: 10px;
  font-weight: 600;
  color: var(--text-3);
}

.tbl tr:last-child td {
  border-bottom: 0;
}

.tbl .num {
  text-align: right;
}

.tbl .strong {
  font-weight: 700;
}

.tag-cell {
  font-size: 10px;
  color: var(--text-2);
}

.m-name {
  margin-bottom: 3px;
}

.m-bar {
  width: 100%;
  max-width: 140px;
  height: 2px;
  background: var(--track);
}

.m-bar i {
  display: block;
  height: 100%;
}

.empty-box {
  padding: 24px 12px;
  text-align: center;
  font-size: 12px;
  color: var(--text-3);
}

.foot {
  flex: none;
  display: flex;
  align-items: center;
  gap: 6px;
  height: 26px;
  padding: 0 12px;
  border-top: 1px solid var(--rule);
  font-size: 10px;
  color: var(--text-3);
  white-space: nowrap;
}
</style>
