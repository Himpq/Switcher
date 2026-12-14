<script setup lang="ts">
import { onMounted, reactive, ref, watch } from 'vue'
import AppIcon from './AppIcon.vue'
import { useAccounts } from '../composables/useAccounts'
import { useSettings } from '../composables/useSettings'
import { useToast } from '../composables/useToast'
import { backend, isTauri } from '../services/backend'
import type { AppConfig, PlatformId } from '../types'

export type SettingsTab = 'general' | PlatformId | 'about'

const props = withDefaults(defineProps<{ initialTab?: SettingsTab }>(), {
  initialTab: 'general'
})
const emit = defineEmits<{ (e: 'close'): void }>()

const { settings, setAutoLaunch, loadAppConfig, saveAppConfig } = useSettings()
const { importCockpitTools } = useAccounts()
const { push } = useToast()

const tab = ref<SettingsTab>(props.initialTab)
watch(
  () => props.initialTab,
  (next) => {
    tab.value = next
  }
)
const importing = ref(false)
const saving = ref(false)

const draft = reactive<AppConfig>({
  globalProxy: '',
  trayEnabled: false,
  autostart: false,
  antigravity: { path: '', args: '' },
  codex: { path: '', args: '' },
  qoder: { path: '', args: '' },
  workbuddy: { path: '', args: '' },
  colab: { path: '', args: '' }
})

const referencedProjects = [
  {
    name: 'Cockpit Tools',
    repo: 'jlcodes99/cockpit-tools',
    url: 'https://github.com/jlcodes99/cockpit-tools',
    desc: '参考本机凭据导入与加解密、多平台配额与切号逻辑、Refresh Token 登录与 Token 用量统计思路'
  },
  {
    name: 'T3 Code',
    repo: 'pingdotgg/t3code',
    url: 'https://github.com/pingdotgg/t3code',
    desc: '参考 Antigravity 模型用量枚举映射（如 1532 / 1533 → gemini-4-neon）对齐'
  }
]

const techStack = ['Tauri v2', 'Vue 3', 'Rust', 'TypeScript']

interface PlatformSectionMeta {
  id: PlatformId
  label: string
  icon: string
  pathTitle: string
  pathDesc: string
  argsTitle: string
  argsDesc: string
  argsPlaceholder: string
  chips?: { label: string; flag: string }[]
}

const platformSections: PlatformSectionMeta[] = [
  {
    id: 'codex',
    label: 'Codex',
    icon: 'codex',
    pathTitle: 'Codex 可执行文件路径',
    pathDesc: '留空则自动探测本地或 Microsoft Store 版 Codex / ChatGPT.exe',
    argsTitle: '启动参数',
    argsDesc: '切换并启动 Codex 时附加的命令行参数（支持引号）',
    argsPlaceholder: '例如：--remote-debugging-port=9222'
  },
  {
    id: 'antigravity',
    label: 'Antigravity',
    icon: 'antigravity',
    pathTitle: 'Antigravity 启动路径',
    pathDesc: '留空则自动探测 Antigravity.exe',
    argsTitle: '启动参数（agy-capsule / 调试端口 / 代理）',
    argsDesc: '留空时自动沿用快捷方式参数；若安装了 agy-capsule 会自动补上 --remote-debugging-port=0',
    argsPlaceholder: '留空自动沿用快捷方式参数（含 --remote-debugging-port=0）',
    chips: [
      { label: '+ --remote-debugging-port=0', flag: '--remote-debugging-port=0' },
      {
        label: '+ Cockpit CDP (5960)',
        flag: '--remote-debugging-address=127.0.0.1 --remote-debugging-port=5960'
      },
      { label: '+ --proxy-server=socks5://127.0.0.1:15555', flag: '--proxy-server=socks5://127.0.0.1:15555' }
    ]
  },
  {
    id: 'qoder',
    label: 'Qoder',
    icon: 'qoder',
    pathTitle: 'Qoder 启动路径',
    pathDesc: '留空则自动探测 Qoder.exe（如仅使用 CLI 可留空）',
    argsTitle: '启动参数',
    argsDesc: '切换并启动 Qoder 时附加的命令行参数',
    argsPlaceholder: '例如：--reuse-window'
  },
  {
    id: 'workbuddy',
    label: 'WorkBuddy',
    icon: 'workbuddy',
    pathTitle: 'WorkBuddy 启动路径',
    pathDesc: '留空则自动通过系统注册表或默认目录探测 WorkBuddy.exe',
    argsTitle: '启动参数',
    argsDesc: '切换并启动 WorkBuddy 时附加的命令行参数',
    argsPlaceholder: '可选'
  },
  {
    id: 'colab',
    label: 'Colab',
    icon: 'colab',
    pathTitle: 'Colab 启动路径',
    pathDesc: 'Colab 切号默认写入 Windows 凭据管理器供 colab CLI 使用，无需配置启动路径',
    argsTitle: '启动参数',
    argsDesc: '可选的附加命令行参数',
    argsPlaceholder: '可选'
  }
]

function syncDraft(cfg: AppConfig) {
  draft.globalProxy = cfg.globalProxy ?? ''
  draft.trayEnabled = Boolean(cfg.trayEnabled)
  draft.autostart = Boolean(cfg.autostart)
  draft.antigravity.path = cfg.antigravity?.path ?? ''
  draft.antigravity.args = cfg.antigravity?.args ?? ''
  draft.codex.path = cfg.codex?.path ?? ''
  draft.codex.args = cfg.codex?.args ?? ''
  draft.qoder.path = cfg.qoder?.path ?? ''
  draft.qoder.args = cfg.qoder?.args ?? ''
  draft.workbuddy.path = cfg.workbuddy?.path ?? ''
  draft.workbuddy.args = cfg.workbuddy?.args ?? ''
  draft.colab.path = cfg.colab?.path ?? ''
  draft.colab.args = cfg.colab?.args ?? ''
}

onMounted(async () => {
  const cfg = await loadAppConfig(true)
  syncDraft(cfg)
})

async function onImportCockpit() {
  if (importing.value) return
  importing.value = true
  try {
    await importCockpitTools()
  } finally {
    importing.value = false
  }
}

async function onSaveConfig(showToast = true) {
  if (saving.value) return
  saving.value = true
  try {
    const saved = await saveAppConfig({
      globalProxy: draft.globalProxy.trim(),
      trayEnabled: draft.trayEnabled,
      autostart: draft.autostart,
      antigravity: {
        path: draft.antigravity.path.trim(),
        args: draft.antigravity.args.trim()
      },
      codex: {
        path: draft.codex.path.trim(),
        args: draft.codex.args.trim()
      },
      qoder: {
        path: draft.qoder.path.trim(),
        args: draft.qoder.args.trim()
      },
      workbuddy: {
        path: draft.workbuddy.path.trim(),
        args: draft.workbuddy.args.trim()
      },
      colab: {
        path: draft.colab.path.trim(),
        args: draft.colab.args.trim()
      }
    })
    syncDraft(saved)
    if (showToast) push('设置已保存')
  } catch (error) {
    push(typeof error === 'string' ? error : error instanceof Error ? error.message : '保存失败')
  } finally {
    saving.value = false
  }
}

async function onToggleTray() {
  draft.trayEnabled = !draft.trayEnabled
  await onSaveConfig(false)
  push(draft.trayEnabled ? '已启用状态栏快捷打开（关闭窗口将后台运行）' : '已关闭状态栏常驻')
}

async function onToggleAutostart() {
  const prev = draft.autostart
  draft.autostart = !prev
  if (saving.value) {
    draft.autostart = prev
    return
  }
  saving.value = true
  try {
    const saved = await saveAppConfig({
      globalProxy: draft.globalProxy.trim(),
      trayEnabled: draft.trayEnabled,
      autostart: draft.autostart,
      antigravity: {
        path: draft.antigravity.path.trim(),
        args: draft.antigravity.args.trim()
      },
      codex: {
        path: draft.codex.path.trim(),
        args: draft.codex.args.trim()
      },
      qoder: {
        path: draft.qoder.path.trim(),
        args: draft.qoder.args.trim()
      },
      workbuddy: {
        path: draft.workbuddy.path.trim(),
        args: draft.workbuddy.args.trim()
      },
      colab: {
        path: draft.colab.path.trim(),
        args: draft.colab.args.trim()
      }
    })
    syncDraft(saved)
    push(saved.autostart ? '已开启开机自启' : '已关闭开机自启')
  } catch (error) {
    draft.autostart = prev
    push(typeof error === 'string' ? error : error instanceof Error ? error.message : '设置开机自启失败')
  } finally {
    saving.value = false
  }
}

async function openRepoUrl(url: string) {
  if (!isTauri) {
    window.open(url, '_blank', 'noopener')
    return
  }
  try {
    await backend.openExternalUrl(url)
  } catch (error) {
    push(typeof error === 'string' ? error : '打开链接失败')
  }
}

function appendArg(platform: PlatformId, flag: string) {
  const cur = draft[platform].args.trim()
  if (cur.includes(flag)) return
  draft[platform].args = cur ? `${cur} ${flag}` : flag
}

function activePlatformSection() {
  return platformSections.find((s) => s.id === tab.value)
}
</script>

<template>
  <div class="page">
    <header class="head">
      <h1 class="mono">SETTINGS</h1>
      <span class="sub">设置</span>
      <span class="spacer" />
      <button class="btn" @click="emit('close')">返回</button>
    </header>

    <div class="shell">
      <nav class="nav" aria-label="设置分类">
        <button
          class="nav-item"
          :class="{ active: tab === 'general' }"
          @click="tab = 'general'"
        >
          <AppIcon name="settings-2" :size="15" />
          <span>通用</span>
        </button>
        <button
          v-for="sec in platformSections"
          :key="sec.id"
          class="nav-item"
          :class="{ active: tab === sec.id }"
          @click="tab = sec.id"
        >
          <AppIcon :name="sec.icon" :size="15" />
          <span>{{ sec.label }}</span>
        </button>
        <div class="nav-gap" />
        <button
          class="nav-item"
          :class="{ active: tab === 'about' }"
          @click="tab = 'about'"
        >
          <AppIcon name="info" :size="15" />
          <span>关于</span>
        </button>
      </nav>

      <div class="panel">
        <div class="panel-inner">
          <template v-if="tab === 'general'">
            <label class="row">
              <span class="row-text">
                <span class="row-title">切换后自动启动</span>
                <span class="row-desc">切号成功后自动启动或重启对应客户端</span>
              </span>
              <button
                class="switch action-ctl"
                role="switch"
                :aria-checked="settings.autoLaunch"
                aria-label="切换后自动启动"
                @click="setAutoLaunch(!settings.autoLaunch)"
              >
                <span class="knob" />
                <span class="state mono">{{ settings.autoLaunch ? 'ON' : 'OFF' }}</span>
              </button>
            </label>

            <label class="row sep">
              <span class="row-text">
                <span class="row-title">开机自启</span>
                <span class="row-desc">登录 Windows 后自动启动 Switcher</span>
              </span>
              <button
                class="switch action-ctl"
                role="switch"
                :aria-checked="draft.autostart"
                aria-label="开机自启"
                :disabled="saving"
                @click="onToggleAutostart"
              >
                <span class="knob" />
                <span class="state mono">{{ draft.autostart ? 'ON' : 'OFF' }}</span>
              </button>
            </label>

            <label class="row sep">
              <span class="row-text">
                <span class="row-title">状态栏快捷打开</span>
                <span class="row-desc">关闭窗口时隐藏到系统托盘，点击图标快速打开</span>
              </span>
              <button
                class="switch action-ctl"
                role="switch"
                :aria-checked="draft.trayEnabled"
                aria-label="状态栏快捷打开"
                :disabled="saving"
                @click="onToggleTray"
              >
                <span class="knob" />
                <span class="state mono">{{ draft.trayEnabled ? 'ON' : 'OFF' }}</span>
              </button>
            </label>

            <div class="block sep">
              <label class="field">
                <span class="row-title">全局出口代理</span>
                <span class="row-desc">
                  支持 HTTP / SOCKS5；若账号单独设置了“查询代理”则优先使用账号代理
                </span>
                <div class="inline-save">
                  <input
                    v-model="draft.globalProxy"
                    class="mono"
                    type="text"
                    placeholder="http://127.0.0.1:7890 或 socks5://127.0.0.1:15555"
                    @keydown.enter="onSaveConfig()"
                  />
                  <button class="btn solid action-ctl" :disabled="saving" @click="onSaveConfig()">
                    保存
                  </button>
                </div>
              </label>
            </div>

            <div class="row sep">
              <span class="row-text">
                <span class="row-title">从 Cockpit Tools 导入</span>
                <span class="row-desc">读取本机 ~/.antigravity_cockpit 并自动去重</span>
              </span>
              <button class="btn action-ctl" :disabled="importing" @click="onImportCockpit">
                <AppIcon
                  :name="importing ? 'refresh-cw' : 'file-json'"
                  :size="12"
                  :class="{ spin: importing }"
                />
                {{ importing ? '导入中' : '一键导入' }}
              </button>
            </div>
          </template>

          <template v-else-if="activePlatformSection()">
            <div class="block">
              <label class="field">
                <span class="row-title">{{ activePlatformSection()!.pathTitle }}</span>
                <span class="row-desc">{{ activePlatformSection()!.pathDesc }}</span>
                <input
                  v-model="draft[activePlatformSection()!.id].path"
                  class="mono"
                  type="text"
                  placeholder="留空自动探测"
                />
              </label>

              <label class="field">
                <span class="row-title">{{ activePlatformSection()!.argsTitle }}</span>
                <span class="row-desc">{{ activePlatformSection()!.argsDesc }}</span>
                <input
                  v-model="draft[activePlatformSection()!.id].args"
                  class="mono"
                  type="text"
                  :placeholder="activePlatformSection()!.argsPlaceholder"
                  @keydown.enter="onSaveConfig()"
                />
              </label>

              <div v-if="activePlatformSection()!.chips?.length" class="chips">
                <button
                  v-for="c in activePlatformSection()!.chips"
                  :key="c.flag"
                  type="button"
                  class="chip mono"
                  @click="appendArg(activePlatformSection()!.id, c.flag)"
                >
                  {{ c.label }}
                </button>
              </div>

              <div class="save-row">
                <button class="btn solid action-ctl" :disabled="saving" @click="onSaveConfig()">
                  保存配置
                </button>
              </div>
            </div>
          </template>

          <template v-else-if="tab === 'about'">
            <div class="about-card">
              <div class="about-head">
                <span class="about-brand mono">SWITCHER</span>
                <span class="about-ver mono">v0.1.0</span>
              </div>
              <p class="row-desc">
                多平台 AI IDE / CLI 账号切换、配额监控与本地 Token 用量统计工具
              </p>
              <div class="about-author mono">
                Author Himpq | Cowork with Gemini, Deepseek, MiniMax M4
              </div>
            </div>

            <div class="block sep">
              <span class="row-title">参考开源项目</span>
              <div class="ref-list">
                <button
                  v-for="proj in referencedProjects"
                  :key="proj.repo"
                  type="button"
                  class="ref-item"
                  @click="openRepoUrl(proj.url)"
                >
                  <div class="ref-top">
                    <span class="ref-name">{{ proj.name }}</span>
                    <span class="ref-repo mono">{{ proj.repo }}</span>
                    <span class="spacer" />
                    <AppIcon name="arrow-up-right" :size="13" class="ref-arrow" />
                  </div>
                  <span class="row-desc">{{ proj.desc }}</span>
                </button>
              </div>
            </div>

            <div class="block sep">
              <span class="row-title">构建技术栈</span>
              <div class="chips">
                <span v-for="t in techStack" :key="t" class="chip mono stack-tag">{{ t }}</span>
              </div>
            </div>
          </template>
        </div>
      </div>
    </div>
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
  font-size: 18px;
  font-weight: 800;
  letter-spacing: 0.02em;
  line-height: 1;
}

.sub {
  padding: 0 5px;
  border: 1px solid var(--soft);
  font-size: 10px;
  line-height: 16px;
  color: var(--text-2);
}

.spacer {
  flex: 1;
  min-width: 0;
}

.shell {
  flex: 1;
  min-height: 0;
  display: flex;
  background: var(--sunken);
}

.nav {
  flex: none;
  display: flex;
  flex-direction: column;
  gap: 6px;
  width: 152px;
  padding: 14px 12px;
  border-right: 1px solid var(--rule);
  background: var(--bg);
}

.nav-item {
  display: flex;
  align-items: center;
  gap: 8px;
  height: 34px;
  padding: 0 10px;
  border: 1px solid transparent;
  font-size: 12px;
  text-align: left;
  color: var(--text-2);
  transition:
    background-color 0.1s,
    border-color 0.1s,
    color 0.1s;
}

.nav-item:hover {
  background: var(--fill);
  color: var(--fg);
}

.nav-item.active {
  border-color: var(--accent-line);
  background: var(--fill);
  color: var(--fg);
  font-weight: 700;
}

.nav-gap {
  flex: 1;
}

.panel {
  flex: 1;
  min-width: 0;
  min-height: 0;
  overflow-y: auto;
  padding: 20px 24px;
}

.panel-inner {
  max-width: 600px;
  display: flex;
  flex-direction: column;
  gap: 18px;
}

.row {
  display: flex;
  align-items: center;
  gap: 20px;
}

label.row {
  cursor: pointer;
}

.sep {
  padding-top: 18px;
  border-top: 1px solid var(--soft);
}

.block {
  display: flex;
  flex-direction: column;
  gap: 16px;
}

.row-text {
  flex: 1;
  min-width: 0;
  display: flex;
  flex-direction: column;
  gap: 4px;
}

.row-title {
  font-size: 12px;
  font-weight: 700;
}

.row-desc {
  font-size: 11px;
  color: var(--text-2);
  line-height: 1.5;
}

.field {
  display: flex;
  flex-direction: column;
  gap: 6px;
}

.field input {
  width: 100%;
  min-width: 0;
}

.inline-save {
  display: flex;
  align-items: center;
  gap: 8px;
}

.inline-save input {
  flex: 1;
  min-width: 0;
}

.save-row {
  display: flex;
  justify-content: flex-end;
  padding-top: 4px;
}

.action-ctl {
  flex: none;
  width: 90px;
  height: 28px;
  padding: 0 8px;
  justify-content: center;
}

.chips {
  display: flex;
  flex-wrap: wrap;
  gap: 6px;
}

.chip {
  padding: 4px 8px;
  border: 1px solid var(--soft);
  font-size: 11px;
  color: var(--text-2);
}

.chip:hover {
  border-color: var(--rule);
  background: var(--fill);
  color: var(--fg);
}

.switch {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  border: 1px solid var(--rule);
  background: transparent;
  color: var(--text-2);
  transition:
    background-color 0.1s,
    border-color 0.1s,
    color 0.1s;
}

.switch:hover {
  background: var(--fill);
  color: var(--fg);
}

.switch[aria-checked='true'] {
  border-color: var(--accent-line);
  background: var(--accent);
  color: var(--accent-fg);
}

.switch[aria-checked='true']:hover {
  background: var(--accent-hover);
  color: var(--accent-fg);
}

.knob {
  width: 10px;
  height: 10px;
  border: 1px solid currentColor;
  background: transparent;
}

.switch[aria-checked='true'] .knob {
  background: currentColor;
}

.about-card {
  display: flex;
  flex-direction: column;
  gap: 8px;
  padding: 14px 16px;
  border: 1px solid var(--rule);
  background: var(--bg);
}

.about-head {
  display: flex;
  align-items: center;
  gap: 8px;
}

.about-brand {
  font-size: 16px;
  font-weight: 800;
  letter-spacing: 0.04em;
}

.about-ver {
  padding: 1px 6px;
  border: 1px solid var(--soft);
  font-size: 10px;
  color: var(--text-2);
}

.about-card p {
  margin: 0;
}

.about-author {
  margin-top: 2px;
  padding-top: 8px;
  border-top: 1px solid var(--soft);
  font-size: 11px;
  color: var(--fg);
}

.ref-list {
  display: flex;
  flex-direction: column;
  gap: 8px;
}

.ref-item {
  display: flex;
  flex-direction: column;
  gap: 4px;
  width: 100%;
  padding: 10px 12px;
  border: 1px solid var(--rule);
  background: var(--bg);
  text-align: left;
  transition:
    background-color 0.1s,
    border-color 0.1s;
}

.ref-item:hover {
  background: var(--fill);
  border-color: var(--accent-line);
}

.ref-top {
  display: flex;
  align-items: center;
  gap: 8px;
  width: 100%;
}

.ref-name {
  font-size: 12px;
  font-weight: 700;
}

.ref-repo {
  font-size: 10px;
  color: var(--text-2);
}

.ref-arrow {
  color: var(--text-2);
}

.stack-tag {
  cursor: default;
}

.stack-tag:hover {
  border-color: var(--soft);
  background: transparent;
  color: var(--text-2);
}

.state {
  font-size: 11px;
  font-weight: 700;
  letter-spacing: 0.04em;
}

@media (max-width: 540px) {
  .shell {
    flex-direction: column;
  }

  .nav {
    flex-direction: row;
    flex-wrap: wrap;
    width: 100%;
    padding: 10px 12px;
    border-right: 0;
    border-bottom: 1px solid var(--rule);
  }

  .nav-item {
    height: 30px;
    padding: 0 8px;
  }

  .panel {
    padding: 16px;
  }
}
</style>
