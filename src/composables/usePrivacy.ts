import { computed, reactive, ref, watch } from 'vue'

export type PrivacyField = 'email' | 'alias' | 'avatar' | 'proxy'

export const PRIVACY_ITEMS: Array<{ key: PrivacyField; label: string }> = [
  { key: 'email', label: '邮箱' },
  { key: 'alias', label: '备注' },
  { key: 'avatar', label: '头像' },
  { key: 'proxy', label: '代理' }
]

const STORAGE_KEY = 'switcher-privacy'
const LEGACY_KEY = 'switcher-hide-email'

function loadInitial() {
  const defaults: Record<PrivacyField, boolean> = {
    email: true,
    alias: false,
    avatar: false,
    proxy: false
  }
  if (typeof localStorage === 'undefined') {
    return { active: false, fields: defaults }
  }
  try {
    const raw = localStorage.getItem(STORAGE_KEY)
    if (raw) {
      const parsed = JSON.parse(raw) as {
        active?: boolean
        fields?: Partial<Record<PrivacyField, boolean>>
      }
      return {
        active: Boolean(parsed.active),
        fields: { ...defaults, ...(parsed.fields ?? {}) }
      }
    }
  } catch {
    // 忽略损坏的本地缓存
  }
  return {
    active: localStorage.getItem(LEGACY_KEY) === '1',
    fields: defaults
  }
}

const initial = loadInitial()
const privacyActive = ref(initial.active)
const hiddenFields = reactive<Record<PrivacyField, boolean>>(initial.fields)

watch(
  [privacyActive, hiddenFields],
  () => {
    if (typeof localStorage === 'undefined') return
    localStorage.setItem(
      STORAGE_KEY,
      JSON.stringify({ active: privacyActive.value, fields: { ...hiddenFields } })
    )
  },
  { deep: true }
)

const hideEmail = computed(() => privacyActive.value && hiddenFields.email)
const hideAlias = computed(() => privacyActive.value && hiddenFields.alias)
const hideAvatar = computed(() => privacyActive.value && hiddenFields.avatar)
const hideProxy = computed(() => privacyActive.value && hiddenFields.proxy)
const anyHidden = computed(
  () => hideEmail.value || hideAlias.value || hideAvatar.value || hideProxy.value
)

export function maskEmail(raw: string): string {
  return raw.includes('@') ? '••••••@••••' : '••••••••••'
}

export function usePrivacy() {
  function togglePrivacy() {
    if (!privacyActive.value && !PRIVACY_ITEMS.some((i) => hiddenFields[i.key])) {
      hiddenFields.email = true
    }
    privacyActive.value = !privacyActive.value
  }

  function toggleField(field: PrivacyField) {
    const next = !hiddenFields[field]
    hiddenFields[field] = next
    if (next) {
      privacyActive.value = true
    } else if (!PRIVACY_ITEMS.some((i) => hiddenFields[i.key])) {
      privacyActive.value = false
    }
  }

  return {
    privacyActive,
    hiddenFields,
    hideEmail,
    hideAlias,
    hideAvatar,
    hideProxy,
    anyHidden,
    togglePrivacy,
    toggleField,
    toggleEmail: togglePrivacy
  }
}
