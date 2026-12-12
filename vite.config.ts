import { defineConfig } from 'vite'
import vue from '@vitejs/plugin-vue'

export default defineConfig({
  plugins: [vue()],
  // Tauri 需要固定端口：端口漂移会导致 devUrl 打不开空白窗口
  clearScreen: false,
  server: {
    port: 5173,
    strictPort: true,
    host: '127.0.0.1',
    watch: {
      // 避免 Rust 编译产物触发前端热更新
      ignored: ['**/src-tauri/**']
    }
  }
})
