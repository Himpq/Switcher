import { ref, watch } from 'vue'

export type Theme = 'light' | 'dark'

const STORAGE_KEY = 'switcher-theme'

const theme = ref<Theme>(
  (document.documentElement.dataset.theme as Theme) ||
    (window.matchMedia('(prefers-color-scheme: dark)').matches ? 'dark' : 'light')
)

watch(
  theme,
  (next) => {
    document.documentElement.dataset.theme = next
    localStorage.setItem(STORAGE_KEY, next)
  },
  { immediate: true }
)

export function useTheme() {
  function toggle() {
    theme.value = theme.value === 'light' ? 'dark' : 'light'
  }
  return { theme, toggle }
}
