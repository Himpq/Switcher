import type { Account, PlatformId, PlatformMeta } from '../types'

export const PLATFORMS: PlatformMeta[] = [
  {
    id: 'codex',
    name: 'Codex',
    icon: 'codex',
    authPath: '~/.codex/auth.json',
    client: 'Codex',
    refreshMinutes: 5
  },
  {
    id: 'antigravity',
    name: 'Antigravity',
    icon: 'antigravity',
    authPath: 'Antigravity 登录状态',
    client: 'Antigravity',
    refreshMinutes: 5
  },
  {
    id: 'qoder',
    name: 'Qoder',
    icon: 'qoder',
    authPath: '~/.qoder/.auth/user',
    client: 'Qoder',
    refreshMinutes: 5
  },
  {
    id: 'workbuddy',
    name: 'WorkBuddy',
    icon: 'workbuddy',
    authPath: 'workbuddy-desktop.info',
    client: 'WorkBuddy',
    refreshMinutes: 5
  },
  {
    id: 'colab',
    name: 'Colab',
    icon: 'colab',
    authPath: 'Windows 凭据管理器 (google-colab-cli)',
    client: 'Colab',
    refreshMinutes: 5
  }
]

export function platformMeta(id: PlatformId): PlatformMeta {
  return PLATFORMS.find((p) => p.id === id)!
}

const now = Date.now()
const MIN = 60_000
const HOUR = 60 * MIN
const DAY = 24 * HOUR
const ago = (ms: number) => now - ms

export function createMockAccounts(): Account[] {
  return [
    /* ---------------- Codex ---------------- */
    {
      id: 'cx-1',
      platform: 'codex',
      email: 'work@acme.dev',
      alias: '主力',
      plan: 'Pro',
      status: 'ok',
      isCurrent: true,
      syncedAt: ago(2 * MIN),
      quotas: [
        { id: 'q5h', label: '5 小时额度', remaining: 46, resetAt: now + 1 * HOUR + 12 * MIN },
        { id: 'qwk', label: '周额度', remaining: 41, resetAt: now + 4 * DAY + 2 * HOUR }
      ]
    },
    {
      id: 'cx-2',
      platform: 'codex',
      email: 'me@gmail.com',
      plan: 'Plus',
      status: 'ok',
      isCurrent: false,
      syncedAt: ago(3 * MIN),
      quotas: [
        { id: 'q5h', label: '5 小时额度', remaining: 96, resetAt: now + 4 * HOUR + 40 * MIN },
        { id: 'qwk', label: '周额度', remaining: 88, resetAt: now + 6 * DAY + 3 * HOUR }
      ]
    },
    {
      id: 'cx-3',
      platform: 'codex',
      email: 'dev@studio.io',
      alias: 'CI 专用',
      plan: 'Team',
      status: 'ok',
      isCurrent: false,
      syncedAt: ago(6 * MIN),
      quotas: [
        { id: 'q5h', label: '5 小时额度', remaining: 12, resetAt: now + 38 * MIN },
        { id: 'qwk', label: '周额度', remaining: 9, resetAt: now + 1 * DAY + 5 * HOUR }
      ]
    },
    {
      id: 'cx-4',
      platform: 'codex',
      email: 'old@corp.cn',
      plan: 'Plus',
      status: 'expired',
      isCurrent: false,
      syncedAt: ago(2 * DAY),
      quotas: [
        { id: 'q5h', label: '5 小时额度', remaining: null, resetAt: null },
        { id: 'qwk', label: '周额度', remaining: null, resetAt: null }
      ]
    },

    /* ---------------- Antigravity ---------------- */
    {
      id: 'ag-1',
      platform: 'antigravity',
      email: 'main@gmail.com',
      alias: '日常',
      plan: 'AI Pro',
      status: 'ok',
      isCurrent: true,
      syncedAt: ago(1 * MIN),
      quotas: [
        { id: 'q5h', label: '5 小时额度', remaining: 64, resetAt: now + 1 * HOUR + 52 * MIN },
        { id: 'qwk', label: '周额度', remaining: 55, resetAt: now + 3 * DAY + 9 * HOUR }
      ],
      models: [
        { id: 'm1', name: 'Sonnet 4.5', remaining: 82, resetAt: now + 1 * HOUR + 52 * MIN },
        { id: 'm2', name: 'Opus 4.5', remaining: 12, resetAt: now + 1 * HOUR + 52 * MIN },
        { id: 'm3', name: 'Gemini 3 Pro', remaining: 100, resetAt: now + 1 * HOUR + 52 * MIN },
        { id: 'm4', name: 'GPT-OSS 120B', remaining: 45, resetAt: now + 3 * DAY + 9 * HOUR }
      ]
    },
    {
      id: 'ag-2',
      platform: 'antigravity',
      email: 'backup@gmail.com',
      plan: 'AI Pro',
      status: 'ok',
      isCurrent: false,
      syncedAt: ago(4 * MIN),
      quotas: [
        { id: 'q5h', label: '5 小时额度', remaining: 100, resetAt: now + 5 * HOUR },
        { id: 'qwk', label: '周额度', remaining: 92, resetAt: now + 6 * DAY + 20 * HOUR }
      ],
      models: [
        { id: 'm1', name: 'Sonnet 4.5', remaining: 100, resetAt: now + 5 * HOUR },
        { id: 'm2', name: 'Opus 4.5', remaining: 100, resetAt: now + 5 * HOUR },
        { id: 'm3', name: 'Gemini 3 Pro', remaining: 100, resetAt: now + 5 * HOUR },
        { id: 'm4', name: 'GPT-OSS 120B', remaining: 90, resetAt: now + 6 * DAY + 20 * HOUR }
      ]
    },
    {
      id: 'ag-3',
      platform: 'antigravity',
      email: 'lab@uni.edu',
      plan: 'Free',
      status: 'ok',
      isCurrent: false,
      syncedAt: ago(9 * MIN),
      quotas: [
        { id: 'q5h', label: '5 小时额度', remaining: 0, resetAt: now + 21 * MIN },
        { id: 'qwk', label: '周额度', remaining: 18, resetAt: now + 2 * DAY + 4 * HOUR }
      ],
      models: [
        { id: 'm1', name: 'Sonnet 4.5', remaining: 0, resetAt: now + 21 * MIN },
        { id: 'm2', name: 'Opus 4.5', remaining: 0, resetAt: now + 21 * MIN },
        { id: 'm3', name: 'Gemini 3 Pro', remaining: 0, resetAt: now + 21 * MIN },
        { id: 'm4', name: 'GPT-OSS 120B', remaining: 30, resetAt: now + 2 * DAY + 4 * HOUR }
      ]
    },

    /* ---------------- Colab ---------------- */
    {
      id: 'cb-1',
      platform: 'colab',
      email: 'gpu-main@gmail.com',
      alias: '主力池',
      plan: 'Pro+',
      status: 'ok',
      isCurrent: true,
      syncedAt: ago(1 * MIN),
      quotas: [{ id: 'cu_balance', label: '计算单元', remaining: 76, resetAt: null, valueText: '380.50 CU · 1.96/hr · 1 实例' }]
    },
    {
      id: 'cb-2',
      platform: 'colab',
      email: 'gpu-spare@gmail.com',
      plan: 'Pro',
      status: 'ok',
      isCurrent: false,
      syncedAt: ago(3 * MIN),
      quotas: [{ id: 'cu_balance', label: '计算单元', remaining: 94, resetAt: null, valueText: '94.20 CU · 0.00/hr · 0 实例' }]
    }
  ]
}
