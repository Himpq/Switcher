<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref } from 'vue'
import AppIcon from './AppIcon.vue'
import AppModal from './AppModal.vue'
import AccountCard from './AccountCard.vue'
import ColabComputePanel from './ColabComputePanel.vue'
import ColabLifePanel from './ColabLifePanel.vue'
import { useColabWorkspace } from '../composables/useColabWorkspace'
import { platformMeta } from '../data/mock'
import { useAccounts } from '../composables/useAccounts'
import { PRIVACY_ITEMS, usePrivacy } from '../composables/usePrivacy'
import { useToast } from '../composables/useToast'
import { isTauri } from '../services/backend'
import type { Account, OAuthSession, PlatformId } from '../types'
import { formatClock } from '../utils/format'

const props = defineProps<{ platformId: PlatformId }>()

const emit = defineEmits<{ (e: 'open-settings'): void }>()

const {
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
  openOauthUrl
} = useAccounts()
const { anyHidden, hiddenFields, togglePrivacy, toggleField } = usePrivacy()
const { push } = useToast()

const privacyMenuOpen = ref(false)
const privacyWrapRef = ref<HTMLElement | null>(null)

function togglePrivacyMenu() {
  privacyMenuOpen.value = !privacyMenuOpen.value
}

function onDocDown(e: MouseEvent) {
  if (!privacyMenuOpen.value) return
  if (privacyWrapRef.value?.contains(e.target as Node)) return
  privacyMenuOpen.value = false
}

function onDocKey(e: KeyboardEvent) {
  if (e.key === 'Escape' && privacyMenuOpen.value) privacyMenuOpen.value = false
}

onMounted(() => {
  document.addEventListener('mousedown', onDocDown)
  window.addEventListener('keydown', onDocKey)
})

const meta = computed(() => platformMeta(props.platformId))
const colabTab = ref<'accounts' | 'compute' | 'life'>('accounts')
const isComputeView = computed(() => props.platformId === 'colab' && colabTab.value === 'compute')
const isLifeView = computed(() => props.platformId === 'colab' && colabTab.value === 'life')
const { activeKeepaliveCount } = useColabWorkspace()
const list = computed(() => byPlatform(props.platformId))
const refreshingAll = computed(() => refreshingPlatforms[props.platformId])

/** 当前账号排最左 → 正常账号 5H 剩余多的靠前 → 无套餐 → 失效账号垫底 */
const sorted = computed(() => {
  const rank = (a: Account) =>
    a.isCurrent ? 0 : a.status === 'ok' ? 1 : a.status === 'no_plan' ? 2 : 3
  const five = (a: Account) => a.quotas[0]?.remaining ?? -1
  return [...list.value].sort((a, b) => rank(a) - rank(b) || five(b) - five(a))
})

async function onRefreshAll() {
  await refreshPlatform(props.platformId)
}

const addOpen = ref(false)
const adding = ref<'oauth' | 'import' | 'rt' | null>(null)
const oauthSession = ref<OAuthSession | null>(null)
const linkCopied = ref(false)
const rtMode = ref(false)
const rtInput = ref('')
const rtError = ref('')
let copyTimer: number | undefined

async function copyText(text: string) {
  await navigator.clipboard.writeText(text)
  linkCopied.value = true
  window.clearTimeout(copyTimer)
  copyTimer = window.setTimeout(() => (linkCopied.value = false), 1500)
  push('已复制验证链接，请在浏览器中打开完成授权')
}

async function cancelPendingOauth() {
  const sid = oauthSession.value?.sessionId
  oauthSession.value = null
  if (sid) {
    await cancelOauthLogin(sid)
  }
}

async function closeAddModal() {
  addOpen.value = false
  adding.value = null
  linkCopied.value = false
  rtMode.value = false
  rtInput.value = ''
  rtError.value = ''
  await cancelPendingOauth()
}

async function onStartOauth(openPicker: boolean) {
  if (adding.value) return
  adding.value = 'oauth'
  try {
    const session = await startOauthLogin(props.platformId, openPicker)
    if (!session) {
      adding.value = null
      return
    }
    oauthSession.value = session
    if (!openPicker) {
      await copyText(session.authUrl).catch(() => push('复制失败，请手动复制下方链接'))
    }
    const ok = await finishOauthLogin(props.platformId, session.sessionId)
    if (oauthSession.value?.sessionId === session.sessionId) {
      oauthSession.value = null
      if (ok) addOpen.value = false
    }
  } finally {
    if (!oauthSession.value) adding.value = null
  }
}

async function onAddImport() {
  if (adding.value) return
  adding.value = 'import'
  try {
    const ok = await addAccount(props.platformId, 'import')
    if (ok) addOpen.value = false
  } finally {
    adding.value = null
  }
}

function openRtMode() {
  rtMode.value = true
  rtError.value = ''
}

function backFromRtMode() {
  if (adding.value === 'rt') return
  rtMode.value = false
  rtError.value = ''
}

async function onSubmitRt() {
  if (adding.value) return
  if (!rtInput.value.trim()) {
    rtError.value = '请先粘贴 Refresh Token 或 JSON'
    return
  }
  adding.value = 'rt'
  rtError.value = ''
  try {
    const res =
      props.platformId === 'colab'
        ? await addColabRefreshTokens(rtInput.value)
        : await addAntigravityRefreshTokens(rtInput.value)
    if (res.ok) {
      await closeAddModal()
    } else if (res.error) {
      rtError.value = res.error
    }
  } finally {
    adding.value = null
  }
}

onBeforeUnmount(() => {
  document.removeEventListener('mousedown', onDocDown)
  window.removeEventListener('keydown', onDocKey)
  window.clearTimeout(copyTimer)
  void cancelPendingOauth()
})

</script>

<template>
  <div class="page">
    <header class="head">
      <div v-if="platformId === 'colab'" class="head-tabs">
        <button
          class="head-tab mono"
          :class="{ active: colabTab === 'accounts' }"
          @click="colabTab = 'accounts'"
        >
          <span>COLAB</span>
          <span class="count mono">{{ list.length }}</span>
        </button>
        <button
          class="head-tab mono"
          :class="{ active: colabTab === 'compute' }"
          @click="colabTab = 'compute'"
        >
          <span>COMPUTE</span>
        </button>
        <button
          class="head-tab mono"
          :class="{ active: colabTab === 'life' }"
          @click="colabTab = 'life'"
        >
          <span>LIFE</span>
          <span v-if="activeKeepaliveCount > 0" class="tab-dot" />
        </button>
      </div>
      <template v-else>
        <h1 class="mono">{{ meta.name.toUpperCase() }}</h1>
        <span class="count mono">{{ list.length }}</span>
      </template>
      <span class="spacer" />
      <div ref="privacyWrapRef" class="privacy-wrap">
        <button
          class="icon-btn"
          :class="{ active: anyHidden }"
          :title="anyHidden ? '显示隐私内容（右键选择隐藏项）' : '隐藏隐私内容（右键选择隐藏项）'"
          :aria-label="anyHidden ? '显示隐私内容' : '隐藏隐私内容'"
          :aria-pressed="anyHidden"
          @click="togglePrivacy"
          @contextmenu.prevent="togglePrivacyMenu"
        >
          <AppIcon :name="anyHidden ? 'eye-off' : 'eye'" :size="13" />
        </button>
        <div v-if="privacyMenuOpen" class="priv-menu" role="menu" aria-label="选择隐藏内容">
          <div class="priv-head">隐藏内容</div>
          <button
            v-for="item in PRIVACY_ITEMS"
            :key="item.key"
            class="priv-item"
            role="menuitemcheckbox"
            :aria-checked="hiddenFields[item.key]"
            @click="toggleField(item.key)"
          >
            <span class="priv-box" :class="{ on: hiddenFields[item.key] }">
              <AppIcon v-if="hiddenFields[item.key]" name="check" :size="10" />
            </span>
            <span>{{ item.label }}</span>
          </button>
        </div>
      </div>
      <button
        class="icon-btn"
        title="刷新全部配额"
        aria-label="刷新全部配额"
        :disabled="refreshingAll"
        @click="onRefreshAll"
      >
        <AppIcon name="refresh-cw" :size="13" :class="{ spin: refreshingAll }" />
      </button>
      <button class="icon-btn" title="设置" aria-label="设置" @click="emit('open-settings')">
        <AppIcon name="settings-2" :size="13" />
      </button>
      <button class="icon-btn" title="添加账号" aria-label="添加账号" @click="addOpen = true">
        <AppIcon name="plus" :size="14" />
      </button>
    </header>

    <ColabComputePanel v-if="isComputeView" :accounts="sorted" />
    <ColabLifePanel v-else-if="isLifeView" />

    <div v-else class="list">
      <AccountCard
        v-for="acc in sorted"
        :key="acc.id"
        :account="acc"
        :now="now"
        :busy="busyOf(acc)"
        @switch="switchAccount"
        @launch="launchAccount"
        @checkin="checkinAccount"
        @refresh="refreshAccount"
        @reauth="reauthAccount"
        @rename="renameAccount"
        @avatar="setAvatar"
        @proxy="setAccountProxy"
        @remove="removeAccount"
      />

      <div v-if="!list.length" class="empty">
        <p>还没有 {{ meta.name }} 账号</p>
        <button class="btn solid" @click="addOpen = true">
          <AppIcon name="plus" :size="12" />添加账号
        </button>
      </div>
    </div>

    <footer class="foot mono">
      <span>同步 {{ formatClock(lastSync[platformId]) }}</span>
      <span class="sep">/</span>
      <span>自动 {{ meta.refreshMinutes }}m</span>
      <span class="spacer" />
      <span>{{ isTauri ? '本机凭据' : '演示数据' }}</span>
    </footer>

    <AppModal :open="addOpen" :title="`添加 ${meta.name} 账号`" @close="closeAddModal">
      <div v-if="oauthSession" class="oauth-wait">
        <div class="wait-head">
          <AppIcon name="refresh-cw" :size="15" class="spin" />
          <span class="wait-title">等待浏览器完成授权…</span>
        </div>
        <p class="wait-desc">
          可通过 Windows「打开方式」选择任意浏览器或配置文件登录，也可以复制下方链接手动打开。
        </p>
        <input
          class="oauth-url mono"
          :value="oauthSession.authUrl"
          readonly
          aria-label="验证链接"
          @focus="($event.target as HTMLInputElement).select()"
        />
        <div class="wait-actions">
          <button class="btn" @click="openOauthUrl(oauthSession.authUrl)">
            <AppIcon name="arrow-up-right" :size="12" />选择浏览器
          </button>
          <button class="btn" @click="copyText(oauthSession.authUrl)">
            <AppIcon :name="linkCopied ? 'check' : 'copy'" :size="12" />
            {{ linkCopied ? '已复制' : '复制链接' }}
          </button>
          <span class="spacer" />
          <button class="btn" @click="cancelPendingOauth">取消</button>
        </div>
      </div>

      <div v-else-if="rtMode" class="rt-pane">
        <p class="wait-desc">
          粘贴单条或批量 Google Refresh Token（<code>1//...</code>），每行一条（支持
          <code>邮箱----1//...</code>），也支持 Cockpit Tools / JSON 凭据格式。
        </p>
        <textarea
          v-model="rtInput"
          class="rt-input mono"
          rows="5"
          placeholder="1//0g...&#10;或每行一条 / 粘贴 JSON 数组"
          :disabled="adding === 'rt'"
          aria-label="Refresh Token"
          @keydown.ctrl.enter.prevent="onSubmitRt"
          @keydown.meta.enter.prevent="onSubmitRt"
        />
        <p v-if="rtError" class="rt-err mono">{{ rtError }}</p>
        <div class="wait-actions">
          <button class="btn" :disabled="adding === 'rt'" @click="backFromRtMode">返回</button>
          <span class="spacer" />
          <button
            class="btn solid"
            :disabled="adding === 'rt' || !rtInput.trim()"
            @click="onSubmitRt"
          >
            <AppIcon
              :name="adding === 'rt' ? 'refresh-cw' : 'key-round'"
              :size="12"
              :class="{ spin: adding === 'rt' }"
            />
            {{ adding === 'rt' ? '验证并拉取中…' : '登录并导入' }}
          </button>
        </div>
      </div>

      <div v-else class="methods">
        <div class="method-group">
          <button class="method" :disabled="adding !== null" @click="onStartOauth(true)">
            <AppIcon
              :name="adding === 'oauth' ? 'refresh-cw' : 'log-in'"
              :size="18"
              :class="{ spin: adding === 'oauth' }"
            />
            <span class="m-text">
              <span class="m-title">跳转到浏览器授权</span>
              <span class="m-desc">呼出 Windows「打开方式」选择浏览器，授权后自动回调并保存</span>
            </span>
          </button>
          <button
            class="sub-action"
            :disabled="adding !== null"
            title="不弹窗，直接生成并复制授权链接"
            @click="onStartOauth(false)"
          >
            <AppIcon :name="linkCopied ? 'check' : 'copy'" :size="12" />
            {{ linkCopied ? '已复制验证链接' : '仅复制验证链接（手动粘贴到指定浏览器）' }}
          </button>
        </div>

        <button
          v-if="platformId === 'antigravity' || platformId === 'colab'"
          class="method"
          :disabled="adding !== null"
          @click="openRtMode"
        >
          <AppIcon name="key-round" :size="18" />
          <span class="m-text">
            <span class="m-title">Refresh Token 登录</span>
            <span class="m-desc">粘贴 1//... Token（支持批量多行或 JSON），免浏览器直接换取凭据</span>
          </span>
        </button>

        <button class="method" :disabled="adding !== null" @click="onAddImport">
          <AppIcon
            :name="adding === 'import' ? 'refresh-cw' : 'file-json'"
            :size="18"
            :class="{ spin: adding === 'import' }"
          />
          <span class="m-text">
            <span class="m-title">{{ isTauri ? '导入本机当前账号' : '导入凭据文件' }}</span>
            <span class="m-desc">{{
              isTauri
                ? `读取本机 ${meta.authPath} 并保存到账号库`
                : `从 ${meta.authPath} 或导出的 JSON 导入`
            }}</span>
          </span>
        </button>
      </div>
      <p v-if="!isTauri" class="note">前端演示：点击任一方式将添加一个示例账号。</p>
    </AppModal>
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
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  font-size: 18px;
  font-weight: 800;
  letter-spacing: 0.02em;
  line-height: 1;
}

.count {
  padding: 0 5px;
  border: 1px solid var(--rule);
  font-size: 10px;
  line-height: 16px;
}

.spacer {
  flex: 1;
  min-width: 0;
}

.sep {
  color: var(--text-3);
}

.head-tabs {
  display: flex;
  align-items: center;
  gap: 14px;
  height: 100%;
}

.head-tab {
  position: relative;
  display: inline-flex;
  align-items: center;
  gap: 7px;
  height: 100%;
  padding: 0 2px;
  border: none;
  background: transparent;
  color: var(--text-3);
  font-size: 17px;
  font-weight: 800;
  letter-spacing: 0.02em;
  line-height: 1;
  cursor: pointer;
}

.head-tab:hover {
  color: var(--text-2);
}

.head-tab.active {
  color: var(--text);
}

.head-tab.active::after {
  content: '';
  position: absolute;
  left: 0;
  right: 0;
  bottom: 0;
  height: 2px;
  background: var(--current);
}

.tab-dot {
  width: 6px;
  height: 6px;
  border-radius: 50%;
  background: var(--current);
}

/* 账号卡片横向排开，排满一行后向下换行；窗口变高只是多出几行，卡片不会被拉长 */
.list {
  flex: 1;
  min-height: 0;
  display: grid;
  grid-template-columns: repeat(auto-fill, minmax(264px, 1fr));
  grid-auto-rows: max-content;
  align-content: start;
  gap: 12px;
  padding: 12px;
  overflow-y: auto;
  background: var(--sunken);
}

.empty {
  grid-column: 1 / -1;
  min-height: 220px;
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  gap: 10px;
  color: var(--text-2);
}

.empty p {
  margin: 0;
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

/* ---------- 添加账号 ---------- */
.methods {
  display: flex;
  flex-direction: column;
  gap: 8px;
}

.method {
  display: flex;
  align-items: center;
  gap: 12px;
  width: 100%;
  padding: 10px 12px;
  border: 1px solid var(--rule);
  text-align: left;
  transition:
    background-color 0.1s,
    color 0.1s;
}

.method:hover {
  background: var(--fill);
}

.method[disabled] {
  opacity: 0.4;
  pointer-events: none;
}

.m-text {
  display: flex;
  flex-direction: column;
  gap: 2px;
  min-width: 0;
}

.m-title {
  font-size: 12px;
  font-weight: 700;
}

.m-desc {
  font-size: 11px;
  opacity: 0.7;
}

.note {
  margin: 10px 0 0;
  font-size: 11px;
  color: var(--text-3);
}

.method-group {
  display: flex;
  flex-direction: column;
}

.sub-action {
  display: flex;
  align-items: center;
  gap: 6px;
  padding: 6px 12px;
  border: 1px solid var(--rule);
  border-top: none;
  background: var(--sunken);
  color: var(--text-2);
  font-size: 11px;
  text-align: left;
  transition:
    background-color 0.1s,
    color 0.1s;
}

.sub-action:hover {
  background: var(--fill);
  color: var(--fg);
}

.sub-action[disabled] {
  opacity: 0.4;
  pointer-events: none;
}

.oauth-wait {
  display: flex;
  flex-direction: column;
  gap: 10px;
}

.wait-head {
  display: flex;
  align-items: center;
  gap: 8px;
}

.wait-title {
  font-size: 13px;
  font-weight: 700;
}

.wait-desc {
  margin: 0;
  font-size: 11px;
  color: var(--text-2);
  line-height: 1.5;
}

.oauth-url {
  width: 100%;
  height: 28px;
  padding: 0 8px;
  border: 1px solid var(--rule);
  background: var(--sunken);
  color: var(--text-2);
  font-size: 11px;
  outline: none;
}

.oauth-url:focus {
  border-color: var(--current);
  color: var(--fg);
}

.wait-actions {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 8px;
}

.rt-pane {
  display: flex;
  flex-direction: column;
  gap: 10px;
}

.rt-pane code {
  font-family: var(--mono);
  font-size: 10px;
  padding: 0 4px;
  border: 1px solid var(--rule);
  background: var(--sunken);
}

.rt-input {
  width: 100%;
  min-height: 92px;
  padding: 8px;
  border: 1px solid var(--rule);
  background: var(--sunken);
  color: var(--fg);
  font-size: 11px;
  line-height: 1.5;
  resize: vertical;
  outline: none;
}

.rt-input:focus {
  border-color: var(--current);
}

.rt-err {
  margin: 0;
  max-height: 76px;
  overflow-y: auto;
  padding: 6px 8px;
  border: 1px solid var(--lv-low);
  background: var(--sunken);
  color: var(--lv-low);
  font-size: 10px;
  line-height: 1.45;
  white-space: pre-wrap;
  word-break: break-all;
}

.privacy-wrap {
  position: relative;
}

.privacy-wrap .icon-btn.active {
  border-color: var(--current);
  color: var(--current);
}

.priv-menu {
  position: absolute;
  top: calc(100% + 4px);
  right: 0;
  z-index: 40;
  min-width: 118px;
  padding: 4px 0;
  border: 1px solid var(--rule);
  background: var(--bg);
  box-shadow: 3px 3px 0 var(--rule);
}

.priv-head {
  padding: 4px 10px 3px;
  font-size: 10px;
  color: var(--text-3);
  border-bottom: 1px solid var(--rule);
}

.priv-item {
  display: flex;
  align-items: center;
  gap: 8px;
  width: 100%;
  padding: 6px 10px;
  font-size: 12px;
  text-align: left;
}

.priv-item:hover {
  background: var(--fill);
}

.priv-box {
  display: grid;
  place-items: center;
  width: 14px;
  height: 14px;
  border: 1px solid var(--rule);
  color: var(--bg);
}

.priv-box.on {
  border-color: var(--current);
  background: var(--current);
}
</style>
