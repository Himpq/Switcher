<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref } from 'vue'
import { maskEmail, usePrivacy } from '../composables/usePrivacy'
import { backend } from '../services/backend'

const props = defineProps<{ id: string; email: string }>()
const emit = defineEmits<{ (e: 'close'): void }>()
const { hideEmail } = usePrivacy()

const form = ref({ login: '', password: '', totp: '', note: '' })
const loaded = ref(false)
const error = ref('')
const showPwd = ref(false)
const copied = ref('')
const code = ref('')
const left = ref(0)
let timer: number | undefined
let dirty = false

onMounted(async () => {
  try {
    form.value = await backend.getAccountNote(props.id)
  } catch (e) {
    error.value = String(e)
  }
  loaded.value = true
  tick()
  timer = window.setInterval(tick, 1000)
})
onBeforeUnmount(() => window.clearInterval(timer))

function base32(input: string): Uint8Array<ArrayBuffer> | null {
  const s = input.replace(/[\s-]/g, '').replace(/=+$/, '').toUpperCase()
  if (s.length < 16 || !/^[A-Z2-7]+$/.test(s)) return null
  const alphabet = 'ABCDEFGHIJKLMNOPQRSTUVWXYZ234567'
  let bits = 0
  let value = 0
  const out: number[] = []
  for (const ch of s) {
    value = (value << 5) | alphabet.indexOf(ch)
    bits += 5
    if (bits >= 8) {
      out.push((value >>> (bits - 8)) & 255)
      bits -= 8
    }
  }
  return new Uint8Array(new ArrayBuffer(out.length)).map((_, i) => out[i])
}

const hasTotp = computed(() => base32(form.value.totp) !== null)

async function tick() {
  const key = base32(form.value.totp)
  const now = Math.floor(Date.now() / 1000)
  left.value = 30 - (now % 30)
  if (!key) {
    code.value = ''
    return
  }
  try {
    const counter = new ArrayBuffer(8)
    new DataView(counter).setBigUint64(0, BigInt(Math.floor(now / 30)))
    const k = await crypto.subtle.importKey('raw', key, { name: 'HMAC', hash: 'SHA-1' }, false, ['sign'])
    const h = new Uint8Array(await crypto.subtle.sign('HMAC', k, counter))
    const o = h[h.length - 1] & 15
    const n =
      ((h[o] & 127) << 24) | (h[o + 1] << 16) | (h[o + 2] << 8) | h[o + 3]
    code.value = String(n % 1_000_000).padStart(6, '0')
  } catch {
    code.value = ''
  }
}

async function copy(label: string, text: string) {
  if (!text) return
  await navigator.clipboard.writeText(text)
  copied.value = label
  window.setTimeout(() => (copied.value = ''), 1200)
}

async function close() {
  if (dirty && loaded.value) {
    try {
      await backend.saveAccountNote(props.id, form.value)
    } catch (e) {
      error.value = String(e)
      return
    }
  }
  emit('close')
}

function touch() {
  dirty = true
  tick()
}
</script>

<template>
  <div class="note" @keydown.esc="close" @contextmenu.prevent.stop="close">
    <header class="n-head">
      <span class="n-title">账号备注</span>
      <span class="n-lock" title="使用 Windows 账户加密存储（DPAPI）">已加密</span>
      <button class="n-done" @click="close">完成</button>
    </header>

    <div class="n-body">
      <label class="row">
        <span>账号</span>
        <input :value="hideEmail ? maskEmail(email) : email" readonly />
        <button type="button" class="mini" @click="copy('login', email)">
          {{ copied === 'login' ? '✓' : '复制' }}
        </button>
      </label>
      <label class="row">
        <span>密码</span>
        <input
          v-model="form.password"
          :type="showPwd ? 'text' : 'password'"
          spellcheck="false"
          autocomplete="off"
          placeholder="密码"
          @input="touch"
        />
        <button type="button" class="mini" @click="showPwd = !showPwd">{{ showPwd ? '隐藏' : '显示' }}</button>
        <button type="button" class="mini" @click="copy('pwd', form.password)">
          {{ copied === 'pwd' ? '✓' : '复制' }}
        </button>
      </label>
      <label class="row">
        <span>2FA</span>
        <input
          v-model="form.totp"
          spellcheck="false"
          autocomplete="off"
          placeholder="TOTP 密钥 / 备份码"
          @input="touch"
        />
        <button type="button" class="mini" @click="copy('totp', form.totp)">
          {{ copied === 'totp' ? '✓' : '复制' }}
        </button>
      </label>
      <div v-if="hasTotp && code" class="code-row">
        <span class="code mono" @click="copy('code', code)">{{ code.slice(0, 3) }} {{ code.slice(3) }}</span>
        <span class="ttl">{{ copied === 'code' ? '已复制' : `${left}s` }}</span>
        <span class="bar"><i :style="{ width: (left / 30) * 100 + '%' }" /></span>
      </div>
      <label class="row note-row">
        <span>备注</span>
        <textarea v-model="form.note" spellcheck="false" placeholder="恢复邮箱、手机号、其他…" @input="touch" />
      </label>
      <p v-if="error" class="err">{{ error }}</p>
    </div>
  </div>
</template>

<style scoped>
.note {
  position: absolute;
  inset: 0;
  z-index: 5;
  display: flex;
  flex-direction: column;
  background: var(--surface);
  animation: note-in 0.22s ease both;
}
@keyframes note-in {
  from {
    opacity: 0;
    filter: blur(3px);
  }
  to {
    opacity: 1;
    filter: none;
  }
}
.n-head {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 10px 12px 6px;
}
.n-title {
  font-weight: 700;
  font-size: 13px;
}
.n-lock {
  font-size: 10px;
  padding: 1px 5px;
  border: 1px solid var(--rule);
  color: var(--current);
}
.n-done {
  margin-left: auto;
  height: 24px;
  padding: 0 12px;
  border: 1px solid var(--rule);
  background: transparent;
  color: inherit;
  cursor: pointer;
  font: inherit;
  font-size: 12px;
}
.n-done:hover {
  background: var(--rule);
}
.n-body {
  flex: 1;
  min-height: 0;
  overflow-y: auto;
  padding: 4px 12px 10px;
  display: flex;
  flex-direction: column;
  gap: 6px;
}
.row {
  display: flex;
  align-items: center;
  gap: 6px;
}
.row > span {
  flex: none;
  width: 32px;
  font-size: 12px;
  opacity: 0.6;
}
.row input,
.row textarea {
  flex: 1;
  min-width: 0;
  height: 26px;
  padding: 0 8px;
  border: 1px solid var(--rule);
  background: transparent;
  color: inherit;
  font: inherit;
  font-size: 12px;
  outline: none;
}
.row textarea {
  height: 60px;
  padding: 6px 8px;
  resize: none;
}
.note-row {
  align-items: flex-start;
}
.row input:focus,
.row textarea:focus {
  border-color: var(--current);
}
.mini {
  flex: none;
  height: 26px;
  padding: 0 8px;
  border: 1px solid var(--rule);
  background: transparent;
  color: inherit;
  font: inherit;
  font-size: 11px;
  cursor: pointer;
}
.mini:hover {
  background: var(--rule);
}
.code-row {
  display: flex;
  align-items: center;
  gap: 8px;
  padding-left: 38px;
}
.code {
  font-size: 18px;
  font-weight: 700;
  letter-spacing: 2px;
  cursor: pointer;
  color: var(--current);
}
.ttl {
  font-size: 11px;
  opacity: 0.6;
  min-width: 34px;
}
.bar {
  flex: 1;
  height: 3px;
  background: var(--rule);
}
.bar i {
  display: block;
  height: 100%;
  background: var(--current);
  transition: width 1s linear;
}
.err {
  margin: 0;
  font-size: 11px;
  color: var(--lv-low);
}
</style>
