import type {
  Account,
  AccountNote,
  AppConfig,
  CheckinResult,
  ColabAssignResult,
  ColabKeepaliveResult,
  ColabRuntime,
  OAuthSession,
  PlatformId,
  TokenStatsResponse
} from '../types'

/** 是否跑在 Tauri 壳里；纯浏览器开发时退回 mock 数据 */
export const isTauri =
  typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window

export interface SwitchResult {
  accounts: Account[]
  launched: boolean
}

export interface CockpitImportResult {
  accounts: Account[]
  imported: number
  skipped: number
}

export interface RtImportFailure {
  label: string
  error: string
}

export interface RtImportResult {
  accounts: Account[]
  imported: string[]
  failed: RtImportFailure[]
}

async function call<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
  const { invoke } = await import('@tauri-apps/api/core')
  return invoke<T>(cmd, args)
}

export const backend = {
  listAccounts: () => call<Account[]>('list_accounts'),
  listColabRuntimes: () => call<ColabRuntime[]>('list_colab_runtimes'),
  assignColabRuntime: (id: string, accelerator: string, highRam: boolean) =>
    call<ColabAssignResult>('assign_colab_runtime', { id, accelerator, highRam }),
  unassignColabRuntime: (id: string, endpoint: string) =>
    call<void>('unassign_colab_runtime', { id, endpoint }),
  keepaliveColabRuntime: (id: string, endpoint: string) =>
    call<ColabKeepaliveResult>('keepalive_colab_runtime', { id, endpoint }),
  checkinWorkbuddy: (id: string) => call<CheckinResult>('checkin_workbuddy', { id }),
  refreshAccount: (id: string) => call<Account[]>('refresh_account', { id }),
  refreshPlatform: (platform: PlatformId) =>
    call<Account[]>('refresh_platform', { platform }),
  switchAccount: (id: string, autoLaunch: boolean) =>
    call<SwitchResult>('switch_account', { id, autoLaunch }),
  launchAccount: (id: string) => call<boolean>('launch_account', { id }),
  renameAccount: (id: string, alias: string) =>
    call<Account[]>('rename_account', { id, alias }),
  setAvatar: (id: string, avatar: string) => call<Account[]>('set_avatar', { id, avatar }),
  cacheAvatar: (id: string) => call<string | null>('cache_avatar', { id }),
  setAccountProxy: (id: string, proxy: string) =>
    call<Account[]>('set_account_proxy', { id, proxy }),
  removeAccount: (id: string) => call<Account[]>('remove_account', { id }),
  reauthAccount: (id: string) => call<Account[]>('reauth_account', { id }),
  importCurrent: (platform: PlatformId) => call<Account[]>('import_current', { platform }),
  addAccount: (platform: PlatformId, method: 'oauth' | 'import') =>
    call<Account[]>('add_account', { platform, method }),
  addAntigravityRefreshTokens: (input: string) =>
    call<RtImportResult>('add_antigravity_refresh_tokens', { input }),
  addColabRefreshTokens: (input: string) =>
    call<RtImportResult>('add_colab_refresh_tokens', { input }),
  startOauthLogin: (platform: PlatformId, openPicker: boolean) =>
    call<OAuthSession>('start_oauth_login', { platform, openPicker }),
  finishOauthLogin: (sessionId: string) =>
    call<Account[]>('finish_oauth_login', { sessionId }),
  cancelOauthLogin: (sessionId: string) =>
    call<void>('cancel_oauth_login', { sessionId }),
  openOauthUrl: (url: string) => call<void>('open_oauth_url', { url }),
  openExternalUrl: (url: string) => call<void>('open_external_url', { url }),
  importCockpitTools: () => call<CockpitImportResult>('import_cockpit_tools'),
  getAccountNote: (id: string) => call<AccountNote>('get_account_note', { id }),
  saveAccountNote: (id: string, note: AccountNote) =>
    call<void>('save_account_note', { id, note }),
  getAppConfig: () => call<AppConfig>('get_app_config'),
  saveAppConfig: (config: AppConfig) => call<AppConfig>('save_app_config', { config }),
  getTokenStats: (days: 1 | 7 | 30, forceRefresh = false) =>
    call<TokenStatsResponse>('get_token_stats', { days, forceRefresh })
}
