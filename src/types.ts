export type PlatformId = 'codex' | 'antigravity' | 'qoder' | 'workbuddy' | 'colab'

export type AccountStatus = 'ok' | 'expired' | 'no_plan'

/** 一个额度窗口：5 小时 / 周 / 代码审查周 等 */
export interface QuotaWindow {
  id: string
  label: string
  /** 剩余百分比 0-100；null 表示未知（授权失效等） */
  remaining: number | null
  /** 重置时间（epoch ms）；null 表示未知 */
  resetAt: number | null
  /** 积分数值展示（如 "166/2650"）；有值时替代右侧“余x%” */
  valueText?: string
}

/** Antigravity 的分模型额度 */
export interface ModelQuota {
  id: string
  name: string
  remaining: number | null
  resetAt: number | null
}

export interface Account {
  id: string
  platform: PlatformId
  email: string
  /** 自定义头像：图片 URL 或 data URL；留空则显示邮箱首字母 */
  avatar?: string
  alias?: string
  /** 分账号查询代理（覆盖全局代理） */
  proxy?: string
  plan: string
  status: AccountStatus
  isCurrent: boolean
  quotas: QuotaWindow[]
  models?: ModelQuota[]
  syncedAt: number
}

export interface PlatformLaunchConfig {
  path: string
  args: string
}

export interface AppConfig {
  globalProxy: string
  trayEnabled: boolean
  autostart: boolean
  antigravity: PlatformLaunchConfig
  codex: PlatformLaunchConfig
  qoder: PlatformLaunchConfig
  workbuddy: PlatformLaunchConfig
  colab: PlatformLaunchConfig
}

export interface PlatformMeta {
  id: PlatformId
  name: string
  /** 图标名，对应 src/assets/icons/<name>.svg */
  icon: string
  /** 切号写入位置，仅作界面提示 */
  authPath: string
  /** 启动按钮文案里的客户端名 */
  client: string
  refreshMinutes: number
}

export interface Toast {
  id: number
  text: string
}

export interface AccountNote {
  login: string
  password: string
  totp: string
  note: string
}

export interface OAuthSession {
  sessionId: string
  authUrl: string
}

export interface ColabRuntime {
  accountId: string
  email: string
  endpoint: string
  accelerator: string
  variant: string
  shape: string
  url?: string
}

export interface ColabAssignResult {
  status: 'assigned' | 'busy' | 'limit' | 'error'
  message: string
  runtime?: ColabRuntime
}

export interface ColabKeepaliveResult {
  alive: boolean
  message: string
  balance?: number
  rate?: number
  runtime?: ColabRuntime
}

export interface CheckinResult {
  accounts: Account[]
  alreadyCheckedIn: boolean
  message: string
  streakDays?: number
  rewardPoints?: number
}

export interface TokenTotals {
  inputTokens: number
  outputTokens: number
  thinkingTokens: number
  cacheReadTokens: number
  cacheWriteTokens: number
  totalTokens: number
  costUsd: number
  cacheSavingsUsd: number
  turns: number
}

export interface PlatformStats extends TokenTotals {
  platform: 'codex' | 'antigravity'
  label: string
}

export interface DailyStats {
  date: string
  codexTokens: number
  antigravityTokens: number
  totalTokens: number
  codexCostUsd: number
  antigravityCostUsd: number
  costUsd: number
  codexTurns: number
  antigravityTurns: number
  turns: number
}

export interface ModelStats extends Omit<TokenTotals, 'cacheSavingsUsd'> {
  platform: 'codex' | 'antigravity'
  modelId: string
  modelName: string
}

export interface TokenStatsResponse {
  days: number
  totals: TokenTotals
  byPlatform: PlatformStats[]
  daily: DailyStats[]
  byModel: ModelStats[]
  scannedAt: number
  cacheHits: number
  parsedFiles: number
  durationMs: number
}
