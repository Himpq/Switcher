import { ref, watch } from 'vue'
import { backend, isTauri } from '../services/backend'
import type { AppConfig } from '../types'

const STORAGE_KEY = 'switcher-settings'
const CONFIG_STORAGE_KEY = 'switcher-app-config'

interface Settings {
  /** 切号后是否自动启动对应客户端 */
  autoLaunch: boolean
}

function defaultAppConfig(): AppConfig {
  return {
    globalProxy: '',
    trayEnabled: false,
    autostart: false,
    antigravity: { path: '', args: '' },
    codex: { path: '', args: '' },
    qoder: { path: '', args: '' },
    workbuddy: { path: '', args: '' },
    colab: { path: '', args: '' }
  }
}

function load(): Settings {
  try {
    const raw = localStorage.getItem(STORAGE_KEY)
    if (raw) {
      const parsed = JSON.parse(raw) as Partial<Settings>
      return { autoLaunch: parsed.autoLaunch !== false }
    }
  } catch {
    /* 读取失败就用默认值 */
  }
  return { autoLaunch: true }
}

function loadLocalConfig(): AppConfig {
  try {
    const raw = localStorage.getItem(CONFIG_STORAGE_KEY)
    if (raw) {
      const parsed = JSON.parse(raw) as Partial<AppConfig>
      return {
        globalProxy: parsed.globalProxy ?? '',
        trayEnabled: Boolean(parsed.trayEnabled),
        autostart: Boolean(parsed.autostart),
        antigravity: {
          path: parsed.antigravity?.path ?? '',
          args: parsed.antigravity?.args ?? ''
        },
        codex: {
          path: parsed.codex?.path ?? '',
          args: parsed.codex?.args ?? ''
        },
        qoder: {
          path: parsed.qoder?.path ?? '',
          args: parsed.qoder?.args ?? ''
        },
        workbuddy: {
          path: parsed.workbuddy?.path ?? '',
          args: parsed.workbuddy?.args ?? ''
        },
        colab: {
          path: parsed.colab?.path ?? '',
          args: parsed.colab?.args ?? ''
        }
      }
    }
  } catch {
    /* 忽略 */
  }
  return defaultAppConfig()
}

const settings = ref<Settings>(load())
const appConfig = ref<AppConfig>(loadLocalConfig())
let configLoaded = false

watch(
  settings,
  (next) => {
    try {
      localStorage.setItem(STORAGE_KEY, JSON.stringify(next))
    } catch {
      /* 忽略写入失败 */
    }
  },
  { deep: true }
)

export function useSettings() {
  function setAutoLaunch(value: boolean) {
    settings.value = { ...settings.value, autoLaunch: value }
  }

  async function loadAppConfig(force = false): Promise<AppConfig> {
    if (!isTauri) return appConfig.value
    if (configLoaded && !force) return appConfig.value
    try {
      appConfig.value = await backend.getAppConfig()
      configLoaded = true
    } catch {
      /* 忽略读取失败 */
    }
    return appConfig.value
  }

  async function saveAppConfig(next: AppConfig): Promise<AppConfig> {
    if (!isTauri) {
      appConfig.value = next
      localStorage.setItem(CONFIG_STORAGE_KEY, JSON.stringify(next))
      return next
    }
    const saved = await backend.saveAppConfig(next)
    appConfig.value = saved
    configLoaded = true
    return saved
  }

  return { settings, setAutoLaunch, appConfig, loadAppConfig, saveAppConfig }
}
