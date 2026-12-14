import { reactive, ref } from 'vue'
import { createMockAccounts, platformMeta } from '../data/mock'
import type { Account, PlatformId } from '../types'
import { useToast } from './useToast'
import { useSettings } from './useSettings'
import { backend, isTauri } from '../services/backend'

/**
 * 账号状态层。
 * - Tauri 里：所有操作走 Rust 后端（真实凭据 / 配额）。
 * - 浏览器里：保留原来的 mock 演示，方便单独调 UI。
 */
const ALL_PLATFORMS: PlatformId[] = ['codex', 'antigravity', 'qoder', 'workbuddy', 'colab']

export type CardAction = 'switch' | 'launch' | 'refresh' | 'reauth' | 'checkin'

const accounts = reactive<Account[]>([])
const busyActions = reactive<Record<string, CardAction>>({})
const refreshingPlatforms = reactive<Record<PlatformId, boolean>>({
  codex: false,
  antigravity: false,
  qoder: false,
  workbuddy: false,
  colab: false
})
const lastSync = ref<Record<PlatformId, number>>({
  codex: Date.now(),
  antigravity: Date.now(),
  qoder: Date.now(),
  workbuddy: Date.now(),
  colab: Date.now()
})
const ready = ref(false)

/** 全局时钟，驱动倒计时文案 */
const now = ref(Date.now())
setInterval(() => {
  now.value = Date.now()
}, 30_000)

const delay = (ms: number) => new Promise<void>((resolve) => setTimeout(resolve, ms))

const DEMO_EMAILS = ['new.dev@outlook.com', 'hello@hey.com', 'ops@infra.sh', 'qa@team.io']
let demoSeq = 0

const cachingAvatars = new Set<string>()
const failedAvatarCache = new Set<string>()

function warmRemoteAvatars(list: Account[]) {
  if (!isTauri) return
  for (const acc of list) {
    const raw = acc.avatar?.trim()
    if (!raw || !/^https?:\/\//i.test(raw)) continue
    const key = `${acc.id}|${raw}`
    if (cachingAvatars.has(key) || failedAvatarCache.has(key)) continue
    cachingAvatars.add(key)
    backend
      .cacheAvatar(acc.id)
      .then((dataUrl) => {
        if (dataUrl && dataUrl.startsWith('data:')) {
          const target = accounts.find((a) => a.id === acc.id)
          if (target && target.avatar?.trim() === raw) {
            target.avatar = dataUrl
          }
        } else {
          failedAvatarCache.add(key)
        }
      })
      .catch(() => {
        failedAvatarCache.add(key)
      })
      .finally(() => {
        cachingAvatars.delete(key)
      })
  }
}

function applyAccounts(list: Account[]) {
  accounts.splice(0, accounts.length, ...list)
  for (const platform of ALL_PLATFORMS) {
    const latest = list
      .filter((a) => a.platform === platform && a.syncedAt > 0)
      .reduce((max, a) => Math.max(max, a.syncedAt), 0)
    if (latest > 0) lastSync.value[platform] = latest
  }
  warmRemoteAvatars(list)
}

let starting: Promise<void> | null = null
let syncListenerBound = false

async function startAutoRefresh() {
  if (!isTauri || syncListenerBound) return
  syncListenerBound = true
  try {
    const { listen } = await import('@tauri-apps/api/event')
    await listen<Account[]>('accounts-updated', (event) => {
      if (Array.isArray(event.payload)) {
        applyAccounts(event.payload)
      }
    })
  } catch (error) {
    syncListenerBound = false
    console.error('[switcher] 绑定后台同步事件失败', error)
  }
}

/** 应用启动时拉一次真实账号列表（只执行一次）。 */
export function initAccounts(): Promise<void> {
  if (starting) return starting

  starting = (async () => {
    if (!isTauri) {
      accounts.splice(0, accounts.length, ...createMockAccounts())
      ready.value = true
      return
    }
    try {
      applyAccounts(await backend.listAccounts())
      startAutoRefresh()
    } catch (error) {
      console.error('[switcher] 读取账号列表失败', error)
    } finally {
      ready.value = true
    }
  })()

  return starting
}

function message(error: unknown): string {
  if (typeof error === 'string') return error
  if (error instanceof Error) return error.message
  return '操作失败'
}

export function useAccounts() {
  const { push } = useToast()
  const { settings } = useSettings()

  const byPlatform = (platform: PlatformId) => accounts.filter((a) => a.platform === platform)

  function find(id: string) {
    return accounts.find((a) => a.id === id)
  }

  function busyOf(account: Account): CardAction | null {
    return busyActions[account.id] ?? (refreshingPlatforms[account.platform] ? 'refresh' : null)
  }

  async function withAccountBusy(id: string, kind: CardAction, fn: () => Promise<void>) {
    if (busyActions[id]) return
    busyActions[id] = kind
    try {
      await fn()
    } finally {
      delete busyActions[id]
    }
  }

  /** 切号：写入目标客户端凭据并按设置决定是否自动启动/重启 */
  async function switchAccount(id: string) {
    const target = find(id)
    if (!target || target.isCurrent || target.status === 'expired') return

    await withAccountBusy(id, 'switch', async () => {
      if (!isTauri) {
        await delay(520)
        for (const a of accounts) {
          if (a.platform === target.platform) a.isCurrent = a.id === id
        }
        target.syncedAt = Date.now()
        lastSync.value[target.platform] = Date.now()
        push(
          settings.value.autoLaunch
            ? `已切换到 ${target.email}，已启动 ${platformMeta(target.platform).client}`
            : `已切换到 ${target.email}`
        )
        return
      }

      try {
        const result = await backend.switchAccount(id, settings.value.autoLaunch)
        applyAccounts(result.accounts)
        lastSync.value[target.platform] = Date.now()
        push(
          result.launched
            ? `已切换到 ${target.email}，已启动 ${platformMeta(target.platform).client}`
            : `已切换到 ${target.email}`
        )
      } catch (error) {
        push(`切换失败：${message(error)}`)
      }
    })
  }

  /** 启动当前账号对应的客户端 */
  async function launchAccount(id: string) {
    const target = find(id)
    if (!target) return

    await withAccountBusy(id, 'launch', async () => {
      if (!isTauri) {
        await delay(360)
        push(`已启动 ${platformMeta(target.platform).client}`)
        return
      }

      try {
        await backend.launchAccount(id)
        push(`已启动 ${platformMeta(target.platform).client}`)
      } catch (error) {
        push(`启动失败：${message(error)}`)
      }
    })
  }

  async function checkinAccount(id: string) {
    const target = find(id)
    if (!target || target.platform !== 'workbuddy' || target.status === 'expired') return

    await withAccountBusy(id, 'checkin', async () => {
      if (!isTauri) {
        await delay(420)
        push('签到成功（演示）')
        return
      }

      try {
        const res = await backend.checkinWorkbuddy(id)
        applyAccounts(res.accounts)
        push(res.message)
      } catch (error) {
        push(`签到失败：${message(error)}`)
      }
    })
  }

  async function refreshAccount(id: string) {
    const target = find(id)
    if (!target) return

    await withAccountBusy(id, 'refresh', async () => {
      if (!isTauri) {
        await delay(420)
        for (const q of target.quotas) {
          if (q.remaining === null) continue
          q.remaining = Math.max(0, Math.min(100, q.remaining + Math.round(Math.random() * 4 - 2)))
        }
        target.models?.forEach((m) => {
          if (m.remaining === null) return
          m.remaining = Math.max(0, Math.min(100, m.remaining + Math.round(Math.random() * 4 - 2)))
        })
        target.syncedAt = Date.now()
        lastSync.value[target.platform] = Date.now()
        push('配额已更新')
        return
      }

      try {
        applyAccounts(await backend.refreshAccount(id))
        push('配额已更新')
      } catch (error) {
        push(`刷新失败：${message(error)}`)
      }
    })
  }

  async function refreshPlatform(platform: PlatformId) {
    if (refreshingPlatforms[platform]) return
    refreshingPlatforms[platform] = true
    try {
      if (!isTauri) {
        await delay(620)
        for (const a of byPlatform(platform)) {
          for (const q of a.quotas) {
            if (q.remaining === null) continue
            q.remaining = Math.max(0, Math.min(100, q.remaining + Math.round(Math.random() * 4 - 2)))
          }
          a.syncedAt = Date.now()
        }
        lastSync.value[platform] = Date.now()
        push('全部配额已刷新')
        return
      }

      try {
        applyAccounts(await backend.refreshPlatform(platform))
        lastSync.value[platform] = Date.now()
        push('全部配额已刷新')
      } catch (error) {
        push(`刷新失败：${message(error)}`)
      }
    } finally {
      refreshingPlatforms[platform] = false
    }
  }

  function renameAccount(id: string, alias: string) {
    const target = find(id)
    if (!target) return

    if (!isTauri) {
      target.alias = alias.trim() || undefined
      push('备注已保存')
      return
    }

    void backend
      .renameAccount(id, alias)
      .then(applyAccounts)
      .then(() => push('备注已保存'))
      .catch((error) => push(`保存失败：${message(error)}`))
  }

  /** 设置自定义头像；传空串恢复成首字母 */
  function setAvatar(id: string, avatar: string) {
    const target = find(id)
    if (!target) return

    if (!isTauri) {
      target.avatar = avatar.trim() || undefined
      push(target.avatar ? '头像已更新' : '已恢复默认头像')
      return
    }

    void backend
      .setAvatar(id, avatar)
      .then(applyAccounts)
      .then(() => push(avatar.trim() ? '头像已更新' : '已恢复默认头像'))
      .catch((error) => push(`保存失败：${message(error)}`))
  }

  /** 设置分账号查询代理；传空串恢复走全局或直连 */
  async function setAccountProxy(id: string, proxy: string): Promise<boolean> {
    const target = find(id)
    if (!target) return false

    const trimmed = proxy.trim()
    if (!isTauri) {
      target.proxy = trimmed || undefined
      push(trimmed ? '查询代理已保存' : '已清除账号代理')
      return true
    }

    try {
      applyAccounts(await backend.setAccountProxy(id, trimmed))
      push(trimmed ? '查询代理已保存' : '已清除账号代理')
      return true
    } catch (error) {
      push(`保存代理失败：${message(error)}`)
      return false
    }
  }

  function removeAccount(id: string) {
    const target = find(id)
    if (!target) return

    if (!isTauri) {
      const i = accounts.findIndex((a) => a.id === id)
      if (i === -1) return
      const [removed] = accounts.splice(i, 1)
      push(`已移除 ${removed.email}`)
      return
    }

    void backend
      .removeAccount(id)
      .then((list) => {
        applyAccounts(list)
        push(`已移除 ${target.email}`)
      })
      .catch((error) => push(`移除失败：${message(error)}`))
  }

  async function reauthAccount(id: string) {
    const target = find(id)
    if (!target) return

    await withAccountBusy(id, 'reauth', async () => {
      if (!isTauri) {
        await delay(700)
        target.status = 'ok'
        target.syncedAt = Date.now()
        for (const q of target.quotas) {
          q.remaining = 100
          q.resetAt = Date.now() + 5 * 3600_000
        }
        push(`${target.email} 重新授权成功`)
        return
      }

      try {
        applyAccounts(await backend.reauthAccount(id))
        push(`${target.email} 已重新授权`)
      } catch (error) {
        push(`重新授权失败：${message(error)}`)
      }
    })
  }

  function finishAccountChange(
    platform: PlatformId,
    before: Set<string>,
    list: Account[],
    verb: 'oauth' | 'import'
  ) {
    applyAccounts(list)
    lastSync.value[platform] = Date.now()
    const added = list.find((a) => !before.has(a.id))
    if (added) {
      push(verb === 'oauth' ? `已登录 ${added.email}` : `已导入 ${added.email}`)
    } else {
      push('账号已是最新')
    }
  }

  function addDemoAccount(platform: PlatformId) {
    const email = DEMO_EMAILS[demoSeq++ % DEMO_EMAILS.length]
    const id = `${platform}-${Date.now()}`
    const hour = 3600_000
    accounts.push({
      id,
      platform,
      email,
      plan: platform === 'codex' ? 'Plus' : 'AI Pro',
      status: 'ok',
      isCurrent: false,
      syncedAt: Date.now(),
      quotas: [
        { id: 'q5h', label: '5 小时额度', remaining: 100, resetAt: Date.now() + 5 * hour },
        { id: 'qwk', label: '周额度', remaining: 100, resetAt: Date.now() + 7 * 24 * hour }
      ],
      models:
        platform === 'antigravity'
          ? [
              { id: 'm1', name: 'Sonnet 4.5', remaining: 100, resetAt: Date.now() + 5 * hour },
              { id: 'm2', name: 'Opus 4.5', remaining: 100, resetAt: Date.now() + 5 * hour },
              { id: 'm3', name: 'Gemini 3 Pro', remaining: 100, resetAt: Date.now() + 5 * hour }
            ]
          : undefined
    })
    push(`已添加 ${email}（演示数据）`)
    return true
  }

  async function addAccount(platform: PlatformId, method: 'oauth' | 'import') {
    if (!isTauri) {
      await delay(800)
      return addDemoAccount(platform)
    }

    const before = new Set(accounts.map((a) => a.id))
    try {
      const list = await backend.addAccount(platform, method)
      finishAccountChange(platform, before, list, method)
      return true
    } catch (error) {
      push(`添加失败：${message(error)}`)
      return false
    }
  }

  async function addAntigravityRefreshTokens(
    input: string
  ): Promise<{ ok: boolean; error?: string }> {
    if (!isTauri) {
      await delay(600)
      addDemoAccount('antigravity')
      return { ok: true }
    }

    try {
      const res = await backend.addAntigravityRefreshTokens(input)
      applyAccounts(res.accounts)
      lastSync.value.antigravity = Date.now()

      if (res.imported.length > 0 && res.failed.length === 0) {
        push(
          res.imported.length === 1
            ? `已登录 ${res.imported[0]}`
            : `已登录 ${res.imported.length} 个 Antigravity 账号`
        )
        return { ok: true }
      }

      const detail = res.failed.map((f) => `${f.label}: ${f.error}`).join('\n')
      if (res.imported.length > 0) {
        push(`成功导入 ${res.imported.length} 个，失败 ${res.failed.length} 个`)
        return { ok: false, error: detail }
      }
      return { ok: false, error: detail || '未导入任何账号' }
    } catch (error) {
      const msg = message(error)
      return { ok: false, error: msg }
    }
  }

  async function addColabRefreshTokens(
    input: string
  ): Promise<{ ok: boolean; error?: string }> {
    if (!isTauri) {
      await delay(600)
      addDemoAccount('colab')
      return { ok: true }
    }

    try {
      const res = await backend.addColabRefreshTokens(input)
      applyAccounts(res.accounts)
      lastSync.value.colab = Date.now()

      if (res.imported.length > 0 && res.failed.length === 0) {
        push(
          res.imported.length === 1
            ? `已登录 ${res.imported[0]}`
            : `已登录 ${res.imported.length} 个 Colab 账号`
        )
        return { ok: true }
      }

      const detail = res.failed.map((f) => `${f.label}: ${f.error}`).join('\n')
      if (res.imported.length > 0) {
        push(`成功导入 ${res.imported.length} 个，失败 ${res.failed.length} 个`)
        return { ok: false, error: detail }
      }
      return { ok: false, error: detail || '未导入任何账号' }
    } catch (error) {
      return { ok: false, error: message(error) }
    }
  }

  async function startOauthLogin(platform: PlatformId, openPicker: boolean) {
    if (!isTauri) {
      return {
        sessionId: `demo-${Date.now()}`,
        authUrl: `https://example.com/oauth/${platform}?demo=1`
      }
    }
    try {
      return await backend.startOauthLogin(platform, openPicker)
    } catch (error) {
      push(`启动授权失败：${message(error)}`)
      return null
    }
  }

  async function finishOauthLogin(platform: PlatformId, sessionId: string) {
    if (!isTauri) {
      await delay(1200)
      return addDemoAccount(platform)
    }
    const before = new Set(accounts.map((a) => a.id))
    try {
      const list = await backend.finishOauthLogin(sessionId)
      finishAccountChange(platform, before, list, 'oauth')
      return true
    } catch (error) {
      const msg = message(error)
      if (!msg.includes('已取消授权')) {
        push(`添加失败：${msg}`)
      }
      return false
    }
  }

  async function cancelOauthLogin(sessionId: string) {
    if (!isTauri) return
    await backend.cancelOauthLogin(sessionId).catch(() => undefined)
  }

  async function openOauthUrl(url: string) {
    if (!isTauri) {
      window.open(url, '_blank', 'noopener')
      return
    }
    try {
      await backend.openOauthUrl(url)
    } catch (error) {
      push(`打开浏览器失败：${message(error)}`)
    }
  }

  async function importCockpitTools() {
    if (!isTauri) {
      push('桌面版支持从本机 Cockpit Tools 一键导入')
      return
    }

    try {
      const res = await backend.importCockpitTools()
      applyAccounts(res.accounts)
      if (res.imported > 0 && res.skipped > 0) {
        push(`已导入 ${res.imported} 个账号，跳过 ${res.skipped} 个重复账号`)
      } else if (res.imported > 0) {
        push(`已从 Cockpit Tools 导入 ${res.imported} 个账号`)
      } else if (res.skipped > 0) {
        push(`账号均已存在，已跳过 ${res.skipped} 个重复账号`)
      } else {
        push('未发现可导入的 Cockpit Tools 账号')
      }
    } catch (error) {
      push(`导入失败：${message(error)}`)
    }
  }

  return {
    accounts,
    ready,
    now,
    lastSync,
    refreshingPlatforms,
    busyOf,
    byPlatform,
    switchAccount,
    launchAccount,
    checkinAccount,
    refreshAccount,
    refreshPlatform,
    renameAccount,
    setAvatar,
    setAccountProxy,
    removeAccount,
    reauthAccount,
    addAccount,
    addAntigravityRefreshTokens,
    addColabRefreshTokens,
    startOauthLogin,
    finishOauthLogin,
    cancelOauthLogin,
    openOauthUrl,
    importCockpitTools
  }
}
