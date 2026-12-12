import { createApp } from 'vue'
import './styles/theme.css'
import App from './App.vue'
import { initAccounts } from './composables/useAccounts'

// 先把账号列表准备好再挂载，避免默认页闪一下。
void initAccounts().finally(() => {
  createApp(App).mount('#app')
})
