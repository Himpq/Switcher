<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, reactive, ref, watch } from 'vue'
import { isTauri } from '../services/backend'
import AppIcon from './AppIcon.vue'
import AppModal from './AppModal.vue'
import NoteCard from './NoteCard.vue'
import QuotaBar from './QuotaBar.vue'
import type { Account, ModelQuota, QuotaWindow } from '../types'
import { formatAgoShort } from '../utils/format'
import { maskEmail, usePrivacy } from '../composables/usePrivacy'
import { useToast } from '../composables/useToast'

const props = defineProps<{
  account: Account
  now: number
  busy?: 'switch' | 'launch' | 'refresh' | 'reauth' | 'checkin' | null
}>()

const noteOpen = ref(false)
const emit = defineEmits<{
  (e: 'switch', id: string): void
  (e: 'launch', id: string): void
  (e: 'refresh', id: string): void
  (e: 'checkin', id: string): void
  (e: 'reauth', id: string): void
  (e: 'rename', id: string, alias: string): void
  (e: 'avatar', id: string, avatar: string): void
  (e: 'proxy', id: string, proxy: string): void
  (e: 'remove', id: string): void
}>()

const { push } = useToast()
const { hideEmail, hideAlias, hideAvatar, hideProxy } = usePrivacy()
const displayEmail = computed(() =>
  hideEmail.value ? maskEmail(props.account.email) : props.account.email
)

type ModelGroupId = 'claude'

interface ModelGroup {
  id: ModelGroupId
  quota: QuotaWindow
  models: ModelQuota[]
}

const detailsOpen = ref(false)
const detailsRef = ref<HTMLElement | null>(null)
const expandedGroups = reactive<Record<ModelGroupId, boolean>>({
  claude: false
})
const expandedRows = reactive<Record<string, boolean>>({})
const groupRefs = reactive<Partial<Record<ModelGroupId, HTMLElement | null>>>({})
const renameOpen = ref(false)
const removeOpen = ref(false)
const avatarOpen = ref(false)
const proxyOpen = ref(false)
const aliasDraft = ref('')
const avatarDraft = ref('')
const proxyDraft = ref('')
const avatarBroken = ref(false)

watch(
  () => props.account.avatar,
  () => {
    avatarBroken.value = false
  }
)

const isExpired = computed(() => props.account.status === 'expired')
const isNoPlan = computed(() => props.account.status === 'no_plan')
const isColab = computed(() => props.account.platform === 'colab')
const colabSummary = computed(
  () => props.account.quotas[0]?.valueText || (props.account.quotas[0]?.remaining != null ? `${props.account.quotas[0].remaining}%` : '—')
)

/** 有自定义头像且未加载失败时才显示图片，否则回退到首字母 */
const showAvatar = computed(() => {
  const src = props.account.avatar?.trim()
  if (!src || avatarBroken.value || hideAvatar.value) return false
  if (isTauri && /^https?:\/\//i.test(src)) return false
  return true
})

const initial = computed(() => (hideAvatar.value ? '•' : props.account.email.charAt(0).toUpperCase()))

/** 同步超过 10 分钟才显示时间，平常不占位置 */
const isStale = computed(() => props.account.syncedAt > 0 && props.now - props.account.syncedAt > 10 * 60_000)

function isClaudePool(m: ModelQuota) {
  const key = `${m.id} ${m.name}`.toLowerCase()
  return !key.includes('gemini')
}

function summarizeGroup(id: ModelGroupId, label: string, list: ModelQuota[]): ModelGroup {
  const known = list.filter((m) => m.remaining !== null)
  let remaining: number | null = null
  let resetAt: number | null = null

  if (known.length > 0) {
    remaining = Math.min(...known.map((m) => m.remaining!))
    const tiedResets = known
      .filter((m) => m.remaining === remaining && m.resetAt !== null)
      .map((m) => m.resetAt!)
    if (tiedResets.length > 0) {
      resetAt = Math.min(...tiedResets)
    } else {
      const anyResets = known.map((m) => m.resetAt).filter((r): r is number => r !== null)
      if (anyResets.length > 0) resetAt = Math.min(...anyResets)
    }
  }

  return {
    id,
    quota: {
      id: `group-${id}`,
      label,
      remaining,
      resetAt
    },
    models: list
  }
}

const modelGroups = computed<ModelGroup[]>(() => {
  if (props.account.platform !== 'antigravity') return []
  const claude = (props.account.models ?? []).filter(isClaudePool)
  if (!claude.length) return []
  return [summarizeGroup('claude', 'Claude', claude)]
})

const resourceList = computed<ModelQuota[]>(() => {
  if (props.account.platform === 'antigravity') return []
  return props.account.models ?? []
})

async function toggleGroup(id: ModelGroupId) {
  const opening = !expandedGroups[id]
  expandedGroups[id] = opening
  if (opening) {
    await nextTick()
    groupRefs[id]?.scrollIntoView({ block: 'nearest', behavior: 'smooth' })
  }
}

async function toggleDetails() {
  const opening = !detailsOpen.value
  detailsOpen.value = opening
  if (opening) {
    await nextTick()
    detailsRef.value?.scrollIntoView({ block: 'nearest', behavior: 'smooth' })
  }
}

function toggleRow(key: string) {
  expandedRows[key] = !expandedRows[key]
}

/** 蓝 = 充足 / 黄 = 偏低 / 红 = 见底 */
function levelOf(remaining: number | null) {
  const v = remaining ?? 0
  return v >= 50 ? 'high' : v >= 20 ? 'mid' : 'low'
}

/* ---------- 更多菜单（fixed 定位，避免被列表裁剪） ---------- */
const moreBtn = ref<HTMLButtonElement | null>(null)
const menuRef = ref<HTMLElement | null>(null)
const menuOpen = ref(false)
const menuPos = reactive({ left: 0, top: 0 })

async function toggleMenu() {
  if (menuOpen.value) {
    menuOpen.value = false
    return
  }
  const el = moreBtn.value
  if (!el) return
  const r = el.getBoundingClientRect()
  menuOpen.value = true
  await nextTick()
  const mw = menuRef.value?.offsetWidth ?? 150
  const mh = menuRef.value?.offsetHeight ?? 110
  menuPos.left = Math.max(8, Math.min(r.right - mw, window.innerWidth - mw - 8))
  // 底部留出提示条位置，放不下就向上展开
  const below = r.bottom + 4
  const fitsBelow = below + mh <= window.innerHeight - 56
  menuPos.top = fitsBelow ? below : Math.max(8, r.top - mh - 4)
}

function onDocPointer(e: MouseEvent) {
  if (!menuOpen.value) return
  const t = e.target as Node
  if (menuRef.value?.contains(t) || moreBtn.value?.contains(t)) return
  menuOpen.value = false
}

onMounted(() => document.addEventListener('mousedown', onDocPointer))
onBeforeUnmount(() => document.removeEventListener('mousedown', onDocPointer))

/* ---------- 操作 ---------- */
const emitAction = emit as (event: 'switch' | 'launch' | 'refresh' | 'reauth' | 'checkin', id: string) => void

function run(kind: 'switch' | 'launch' | 'refresh' | 'reauth' | 'checkin') {
  if (props.busy) return
  emitAction(kind, props.account.id)
}

function openRename() {
  menuOpen.value = false
  aliasDraft.value = props.account.alias ?? ''
  renameOpen.value = true
}

function confirmRename() {
  emit('rename', props.account.id, aliasDraft.value)
  renameOpen.value = false
}

function openAvatar() {
  menuOpen.value = false
  avatarDraft.value = props.account.avatar ?? ''
  avatarBroken.value = false
  avatarOpen.value = true
}

function openProxy() {
  menuOpen.value = false
  proxyDraft.value = props.account.proxy ?? ''
  proxyOpen.value = true
}

function confirmProxy() {
  proxyOpen.value = false
  emit('proxy', props.account.id, proxyDraft.value)
}

function clearProxy() {
  proxyDraft.value = ''
  confirmProxy()
}

function confirmAvatar() {
  avatarOpen.value = false
  emit('avatar', props.account.id, avatarDraft.value)
}

function clearAvatar() {
  avatarDraft.value = ''
  confirmAvatar()
}

/** 选本地图片：转成 data URL 存下来，前端演示不涉及上传 */
function onPickFile(e: Event) {
  const input = e.target as HTMLInputElement
  const file = input.files?.[0]
  if (!file) return
  const reader = new FileReader()
  reader.onload = () => {
    avatarDraft.value = String(reader.result ?? '')
  }
  reader.readAsDataURL(file)
  input.value = ''
}

function openRemove() {
  menuOpen.value = false
  removeOpen.value = true
}

function confirmRemove() {
  removeOpen.value = false
  emit('remove', props.account.id)
}

async function copyEmail() {
  menuOpen.value = false
  try {
    await navigator.clipboard.writeText(props.account.email)
    push('已复制邮箱')
  } catch {
    push(`邮箱：${props.account.email}`)
  }
}
</script>

<template>
  <section
    class="card"
    :class="{ current: account.isCurrent, expired: isExpired, compact: isColab }"
    :aria-label="hideEmail ? undefined : account.email"
    @contextmenu.prevent="!isColab && (noteOpen = true)"
  >
    <NoteCard v-if="noteOpen" :id="account.id" :email="account.email" @close="noteOpen = false" />
    <header class="head">
      <div class="avatar mono">
        <img
          v-if="showAvatar"
          :src="account.avatar"
          alt=""
          @error="avatarBroken = true"
        />
        <template v-else>{{ initial }}</template>
      </div>
      <div class="ident">
        <div class="email mono" :title="hideEmail ? undefined : account.email">{{ displayEmail }}</div>
        <div class="meta">
          <span class="tag mono">{{ account.plan }}</span>
          <span v-if="account.proxy && !hideProxy" class="tag mono" :title="`查询代理: ${account.proxy}`">代理</span>
          <span v-if="account.alias && !hideAlias" class="alias">{{ account.alias }}</span>
          <span v-if="isStale" class="sync mono">{{ formatAgoShort(account.syncedAt, now) }}</span>
        </div>
      </div>
      <span v-if="account.isCurrent" class="badge now">当前</span>
      <span v-else-if="isExpired" class="badge">
        <AppIcon name="triangle-alert" :size="10" />失效
      </span>
      <span v-else-if="isNoPlan" class="badge muted">无套餐</span>
    </header>

    <div v-if="isColab" class="compact-body">
      <div class="compact-stat mono" :title="isExpired ? '授权已失效，重新授权后恢复' : colabSummary">
        <template v-if="isExpired">授权已失效，重新授权后恢复</template>
        <template v-else>{{ colabSummary }}</template>
      </div>
      <div class="compact-actions">
        <button v-if="isExpired" class="btn solid sm" :disabled="busy !== null" @click="run('reauth')">
          <AppIcon name="key-round" :size="11" :class="{ spin: busy === 'reauth' }" />
          {{ busy === 'reauth' ? '授权中…' : '重新授权' }}
        </button>
        <button v-else-if="!account.isCurrent" class="btn solid sm" :disabled="busy !== null" @click="run('switch')">
          <AppIcon
            :name="busy === 'switch' ? 'refresh-cw' : 'arrow-left-right'"
            :size="11"
            :class="{ spin: busy === 'switch' }"
          />
          {{ busy === 'switch' ? '切换中…' : '切换' }}
        </button>
        <span v-else class="active-pill mono">当前激活</span>
        <span class="spacer" />
        <button
          class="icon-btn"
          title="刷新配额"
          aria-label="刷新配额"
          :disabled="isExpired || busy !== null"
          @click="run('refresh')"
        >
          <AppIcon name="refresh-cw" :size="13" :class="{ spin: busy === 'refresh' }" />
        </button>
        <button ref="moreBtn" class="icon-btn" title="更多" aria-label="更多" @click="toggleMenu">
          <AppIcon name="more-horizontal" :size="13" />
        </button>
      </div>
    </div>

    <template v-else>
    <div class="card-body">
      <div v-if="isExpired" class="notice">
        <AppIcon name="triangle-alert" :size="13" />
        <span>授权已失效，配额未知。重新授权后恢复额度显示。</span>
      </div>

      <div v-else-if="isNoPlan" class="notice">
        <AppIcon name="clock" :size="13" />
        <span>当前账号暂无可用订阅套餐或有效额度。</span>
      </div>

      <div v-else class="quotas">
        <QuotaBar v-for="q in account.quotas" :key="q.id" :quota="q" :now="now" />
      </div>

      <div v-if="modelGroups.length && !isExpired" class="models">
        <div
          v-for="g in modelGroups"
          :key="g.id"
          :ref="(el) => (groupRefs[g.id] = el as HTMLElement | null)"
          class="model-group"
        >
          <QuotaBar
            :quota="g.quota"
            :now="now"
            expandable
            :expanded="expandedGroups[g.id]"
            :count="g.models.length"
            @toggle="toggleGroup(g.id)"
          />
          <div v-if="expandedGroups[g.id]" class="model-list">
            <div
              v-for="m in g.models"
              :key="m.id"
              class="model-row clickable"
              :class="{ open: expandedRows[`${g.id}:${m.id}`] }"
              @click="toggleRow(`${g.id}:${m.id}`)"
            >
              <span class="m-name mono" :title="m.name">{{ m.name }}</span>
              <span class="m-track">
                <i :class="levelOf(m.remaining)" :style="{ width: `${m.remaining ?? 0}%` }" />
              </span>
              <span class="m-val mono">{{ m.remaining === null ? '—' : `${m.remaining}%` }}</span>
            </div>
          </div>
        </div>
      </div>

      <div v-else-if="resourceList.length && !isExpired" ref="detailsRef" class="models">
        <button class="res-toggle" :aria-expanded="detailsOpen" @click="toggleDetails">
          <AppIcon :name="detailsOpen ? 'chevron-down' : 'chevron-right'" :size="11" />
          <span>资源明细 · {{ resourceList.length }}</span>
        </button>
        <div v-if="detailsOpen" class="model-list">
          <div v-for="m in resourceList" :key="m.id" class="model-row wrap">
            <span class="m-name mono" :title="m.name">{{ m.name }}</span>
            <span class="m-track">
              <i :class="levelOf(m.remaining)" :style="{ width: `${m.remaining ?? 0}%` }" />
            </span>
            <span class="m-val mono">{{ m.remaining === null ? '—' : `${m.remaining}%` }}</span>
          </div>
        </div>
      </div>
    </div>

    <svg v-if="account.isCurrent" class="deco" viewBox="0 0 200 130" aria-hidden="true">
      <circle cx="200" cy="130" r="46" />
      <circle cx="200" cy="130" r="72" />
      <circle cx="200" cy="130" r="98" />
      <circle cx="200" cy="130" r="124" />
    </svg>

    <footer class="foot">
      <template v-if="isExpired">
        <button class="btn solid" :disabled="busy !== null" @click="run('reauth')">
          <AppIcon name="key-round" :size="12" :class="{ spin: busy === 'reauth' }" />
          {{ busy === 'reauth' ? '授权中…' : '重新授权' }}
        </button>
      </template>

      <template v-else-if="!account.isCurrent">
        <button class="btn solid" :disabled="busy !== null" @click="run('switch')">
          <AppIcon
            :name="busy === 'switch' ? 'refresh-cw' : 'arrow-left-right'"
            :size="12"
            :class="{ spin: busy === 'switch' }"
          />
          {{ busy === 'switch' ? '切换中…' : '切换' }}
        </button>
      </template>

      <template v-else>
        <button class="btn solid" :disabled="busy !== null" @click="run('launch')">
          <AppIcon
            :name="busy === 'launch' ? 'refresh-cw' : 'play'"
            :size="12"
            :class="{ spin: busy === 'launch' }"
          />
          {{ busy === 'launch' ? '启动中…' : '启动' }}
        </button>
      </template>

      <span class="spacer" />

      <button
        v-if="account.platform === 'workbuddy'"
        class="icon-btn"
        title="每日签到"
        aria-label="每日签到"
        :disabled="isExpired || busy !== null"
        @click="run('checkin')"
      >
        <AppIcon
          :name="busy === 'checkin' ? 'refresh-cw' : 'check'"
          :size="13"
          :class="{ spin: busy === 'checkin' }"
        />
      </button>

      <button
        class="icon-btn"
        title="刷新配额"
        aria-label="刷新配额"
        :disabled="isExpired || busy !== null"
        @click="run('refresh')"
      >
        <AppIcon name="refresh-cw" :size="13" :class="{ spin: busy === 'refresh' }" />
      </button>
      <button ref="moreBtn" class="icon-btn" title="更多" aria-label="更多" @click="toggleMenu">
        <AppIcon name="more-horizontal" :size="13" />
      </button>
    </footer>
    </template>

    <!-- 更多菜单 -->
    <Teleport to="body">
      <div
        v-if="menuOpen"
        ref="menuRef"
        class="menu"
        :style="{ left: `${menuPos.left}px`, top: `${menuPos.top}px` }"
      >
        <button class="menu-item" @click="openRename">
          <AppIcon name="pencil" :size="12" />备注
        </button>
        <button class="menu-item" @click="openAvatar">
          <AppIcon name="image" :size="12" />头像
        </button>
        <button class="menu-item" @click="openProxy">
          <AppIcon name="zap" :size="12" />查询代理
        </button>
        <button class="menu-item" @click="copyEmail">
          <AppIcon name="copy" :size="12" />复制邮箱
        </button>
        <div class="menu-sep" />
        <button class="menu-item" :disabled="account.isCurrent" @click="openRemove">
          <AppIcon name="trash-2" :size="12" />移除账号
        </button>
        <div v-if="account.isCurrent" class="menu-note">当前使用中，先切换再移除</div>
      </div>
    </Teleport>

    <AppModal :open="renameOpen" title="账号备注" @close="renameOpen = false">
      <label class="field">
        <span class="field-label">备注名（留空则清除）</span>
        <input
          v-model="aliasDraft"
          type="text"
          maxlength="16"
          placeholder="例如：主力 / CI 专用"
          @keydown.enter="confirmRename"
        />
      </label>
      <template #actions>
        <button class="btn" @click="renameOpen = false">取消</button>
        <button class="btn solid" @click="confirmRename">保存</button>
      </template>
    </AppModal>

    <AppModal :open="avatarOpen" title="账号头像" @close="avatarOpen = false">
      <div class="avatar-editor">
        <div class="avatar preview mono">
          <img v-if="avatarDraft" :src="avatarDraft" alt="" />
          <template v-else>{{ initial }}</template>
        </div>
        <label class="field">
          <span class="field-label">图片地址</span>
          <input
            v-model="avatarDraft"
            type="text"
            placeholder="https://… 或 data:image/…"
            @keydown.enter="confirmAvatar"
          />
        </label>
        <label class="file-btn">
          <AppIcon name="image" :size="12" />选择本地图片
          <input type="file" accept="image/*" hidden @change="onPickFile" />
        </label>
      </div>
      <template #actions>
        <button class="btn ghost" @click="clearAvatar">恢复默认</button>
        <button class="btn" @click="avatarOpen = false">取消</button>
        <button class="btn solid" @click="confirmAvatar">保存</button>
      </template>
    </AppModal>

    <AppModal :open="proxyOpen" title="分账号查询代理" @close="proxyOpen = false">
      <label class="field">
        <span class="field-label">代理地址（优先于全局代理，留空继承全局）</span>
        <input
          v-model="proxyDraft"
          class="mono"
          type="text"
          placeholder="http://127.0.0.1:7890 或 socks5://127.0.0.1:15555"
          @keydown.enter="confirmProxy"
        />
      </label>
      <template #actions>
        <button class="btn ghost" @click="clearProxy">清除</button>
        <button class="btn" @click="proxyOpen = false">取消</button>
        <button class="btn solid" @click="confirmProxy">保存</button>
      </template>
    </AppModal>

    <AppModal :open="removeOpen" title="移除账号" @close="removeOpen = false">
      <p class="confirm-text">
        将移除 <span class="mono strong">{{ account.email }}</span> 的本地记录与凭据，额度缓存一并清除。此操作不可撤销。
      </p>
      <template #actions>
        <button class="btn" @click="removeOpen = false">取消</button>
        <button class="btn solid" @click="confirmRemove">移除</button>
      </template>
    </AppModal>
  </section>
</template>

<style scoped>
/* 卡片是网格单元：宽度由列决定，高度统一，不会被窗口拉长 */
.card {
  position: relative;
  min-width: 0;
  height: var(--card-h);
  display: flex;
  flex-direction: column;
  border: 1px solid var(--rule);
  background: var(--surface);
}

/* 当前账号：克制翡翠绿框 + 同色圆弧装饰，不压文字 */
.card.current {
  border-color: var(--current);
  box-shadow: inset 0 0 0 1px var(--current);
}

.card.expired {
  border-style: dashed;
}

.card.compact {
  height: auto;
}

.compact-body {
  position: relative;
  z-index: 1;
  display: flex;
  flex-direction: column;
  gap: 8px;
  padding: 6px 10px 8px;
  border-top: 1px solid var(--inner-rule);
}

.compact-stat {
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  font-size: 11px;
  line-height: 16px;
  color: var(--text-2);
}

.card.expired .compact-stat {
  color: var(--danger, #e5534b);
}

.compact-actions {
  display: flex;
  align-items: center;
  gap: 6px;
}

.btn.sm {
  height: 26px;
  padding: 0 9px;
  font-size: 11px;
}

.active-pill {
  padding: 0 6px;
  font-size: 10px;
  color: var(--current);
}

.head {
  position: relative;
  z-index: 1;
  flex: none;
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 8px 10px;
}

.avatar {
  flex: none;
  display: grid;
  place-items: center;
  width: 26px;
  height: 26px;
  border: 1px solid var(--rule);
  font-size: 13px;
  font-weight: 700;
  overflow: hidden;
}

.avatar img {
  width: 100%;
  height: 100%;
  object-fit: cover;
}

.card.current .avatar {
  border-color: var(--current);
  color: var(--current);
}

.ident {
  flex: 1;
  min-width: 0;
  display: flex;
  flex-direction: column;
  gap: 2px;
}

.email {
  font-size: 12px;
  line-height: 16px;
  font-weight: 700;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.meta {
  display: flex;
  align-items: center;
  gap: 6px;
  overflow: hidden;
  white-space: nowrap;
}

.tag {
  flex: none;
  padding: 0 4px;
  border: 1px solid var(--inner-rule);
  font-size: 9px;
  line-height: 13px;
  text-transform: uppercase;
}

.alias {
  flex: 0 1 auto;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  font-size: 11px;
  color: var(--text-2);
}

.sync {
  flex: none;
  font-size: 10px;
  color: var(--text-3);
}

.badge {
  flex: none;
  display: inline-flex;
  align-items: center;
  gap: 4px;
  height: 18px;
  padding: 0 6px;
  border: 1px solid var(--rule);
  font-size: 10px;
  font-weight: 700;
  letter-spacing: 0.04em;
}

.badge.now {
  border-color: var(--current);
  background: var(--current);
  color: var(--current-fg);
}

.badge.muted {
  color: var(--text-2);
  border-color: var(--soft);
}

.card-body {
  position: relative;
  z-index: 1;
  flex: 1 1 0;
  min-height: 0;
  overflow-y: auto;
  display: flex;
  flex-direction: column;
}

.card-body::-webkit-scrollbar {
  width: 4px;
}

.quotas {
  flex: none;
  display: flex;
  flex-direction: column;
  gap: 8px;
  padding: 0 10px 8px;
}

.notice {
  flex: none;
  display: flex;
  align-items: flex-start;
  gap: 8px;
  margin: 0 10px 8px;
  padding: 8px;
  background: var(--raised);
  font-size: 11px;
  line-height: 1.55;
  color: var(--text-2);
}

.notice .icon {
  margin-top: 2px;
}

.models {
  flex: none;
  display: flex;
  flex-direction: column;
  gap: 8px;
  padding: 7px 10px 8px;
  border-top: 1px solid var(--soft);
}

.model-group {
  display: flex;
  flex-direction: column;
}

.res-toggle {
  display: flex;
  align-items: center;
  gap: 5px;
  height: 20px;
  font-size: 11px;
  color: var(--text-2);
}

.res-toggle:hover {
  color: var(--fg);
}

.model-list {
  display: flex;
  flex-direction: column;
  gap: 5px;
  padding: 6px 0 2px 10px;
}

.model-row {
  display: grid;
  grid-template-columns: minmax(0, 1fr) 48px 32px;
  align-items: center;
  gap: 8px;
  font-size: 11px;
  line-height: 15px;
}

.model-row.clickable {
  cursor: pointer;
}

.model-row.wrap,
.model-row.open {
  align-items: start;
}

.m-name {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.model-row.wrap .m-name,
.model-row.open .m-name {
  overflow: visible;
  text-overflow: clip;
  white-space: normal;
  overflow-wrap: anywhere;
}

.model-row.wrap .m-track,
.model-row.open .m-track {
  margin-top: 4px;
}

.m-track {
  height: 6px;
  border: 1px solid var(--inner-rule);
  background: var(--track);
}

.m-track i {
  display: block;
  height: 100%;
}

.m-track i.high {
  background: var(--lv-high);
}

.m-track i.mid {
  background: var(--lv-mid);
}

.m-track i.low {
  background: var(--lv-low);
}

.m-val {
  text-align: right;
  font-weight: 700;
}

/* 当前账号的装饰：右下角几道同心圆弧，只占空白区 */
.deco {
  position: absolute;
  right: 0;
  bottom: 43px;
  z-index: 0;
  width: 180px;
  height: 117px;
  fill: none;
  stroke: var(--current-deco);
  stroke-width: 2;
  pointer-events: none;
}

.deco circle:nth-child(1) {
  stroke-width: 5;
}

.deco circle:nth-child(2) {
  stroke-width: 3;
}

.foot {
  position: relative;
  z-index: 1;
  flex: none;
  display: flex;
  align-items: center;
  gap: 6px;
  padding: 8px 10px;
  border-top: 1px solid var(--soft);
}

.foot .btn {
  padding: 0 8px;
}

.spacer {
  flex: 1;
  min-width: 0;
}

/* ---------- 菜单 ---------- */
.menu {
  position: fixed;
  z-index: 50;
  min-width: 150px;
  padding: 4px 0;
  border: 1px solid var(--rule);
  background: var(--bg);
  box-shadow: 3px 3px 0 var(--rule);
}

.menu-item {
  display: flex;
  align-items: center;
  gap: 8px;
  width: 100%;
  height: 28px;
  padding: 0 12px;
  font-size: 12px;
  text-align: left;
}

.menu-item:hover {
  background: var(--fill);
}

.menu-item[disabled] {
  opacity: 0.4;
  pointer-events: none;
}

.menu-sep {
  height: 1px;
  margin: 4px 0;
  background: var(--soft);
}

.menu-note {
  padding: 2px 12px 6px;
  font-size: 10px;
  color: var(--text-3);
}

.field {
  display: flex;
  flex-direction: column;
  gap: 6px;
}

.field-label {
  font-size: 11px;
  color: var(--text-2);
}

.field input {
  width: 100%;
}

.avatar-editor {
  display: flex;
  flex-direction: column;
  gap: 10px;
}

.avatar.preview {
  width: 48px;
  height: 48px;
  font-size: 20px;
}

.file-btn {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  gap: 6px;
  height: 26px;
  border: 1px solid var(--rule);
  font-size: 12px;
  cursor: pointer;
}

.file-btn:hover {
  background: var(--fill);
}

.confirm-text {
  margin: 0;
  font-size: 12px;
  line-height: 1.7;
}

.strong {
  font-weight: 700;
}
</style>
