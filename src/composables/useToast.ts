import { reactive } from 'vue'
import type { Toast } from '../types'

const toasts = reactive<Toast[]>([])
let seq = 0

export function useToast() {
  function push(text: string, duration = 2200) {
    const id = ++seq
    toasts.push({ id, text })
    setTimeout(() => {
      const i = toasts.findIndex((t) => t.id === id)
      if (i !== -1) toasts.splice(i, 1)
    }, duration)
  }
  return { toasts, push }
}
