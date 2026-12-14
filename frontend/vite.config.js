import { defineConfig } from 'vite'
import vue from '@vitejs/plugin-vue'

// base '/static/' 与原版一致（页面 URL 为 /static/dashboard 等，
// 后端 SPA fallback 覆盖深链）；dev/preview 时 /api 代理到本地 Rust 后端。
export default defineConfig({
  plugins: [vue()],
  base: '/static/',
  build: {
    outDir: 'dist',
    emptyOutDir: true
  },
  server: {
    proxy: {
      '/api': 'http://127.0.0.1:8000'
    }
  },
  preview: {
    proxy: {
      '/api': 'http://127.0.0.1:8000'
    }
  }
})
