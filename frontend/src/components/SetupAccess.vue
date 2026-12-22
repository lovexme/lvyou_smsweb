<script setup>
import { ref } from 'vue'
import AppIcon from './AppIcon.vue'

defineProps({ busy: Boolean, error: String })
const emit = defineEmits(['verify', 'dismiss'])
const input = ref(null)
const code = ref('')
const reveal = ref(false)
const hint = ref('')
function submit() {
  const value = code.value.trim()
  if (!value) {
    hint.value = '请粘贴数据目录中的一次性设置码。'
    input.value?.focus()
    return
  }
  reveal.value = false
  emit('verify', value)
}
</script>

<template>
  <div class="access-panel">
    <section class="access-form">
      <div class="mark"><AppIcon name="key" :size="25"/></div>
      <h2>验证安装权限</h2>
      <p>首次使用绿邮，请从服务器读取一次性设置码。验证后即可查看部署环境、创建管理员密码。</p>
      <form @submit.prevent="submit" novalidate>
        <label for="setup-code">一次性设置码</label>
        <div class="secret-field">
          <input ref="input" id="setup-code" v-model="code" required autocomplete="off" :type="reveal ? 'text' : 'password'"
            spellcheck="false" autocapitalize="off" placeholder="粘贴设置码" :disabled="busy" :aria-invalid="!!(hint || error)"
            aria-describedby="setup-code-tip" @input="hint = ''; emit('dismiss')" />
          <button type="button" class="reveal" :aria-label="reveal ? '隐藏设置码' : '显示设置码'" :disabled="busy" @click="reveal = !reveal">
            <AppIcon :name="reveal ? 'hidden' : 'detail'" :size="19" />
          </button>
        </div>
        <p v-if="hint || error" class="error" role="alert">{{ hint || error }}</p>
        <p class="note" id="setup-code-tip">未完成设置就重启服务时，设置码会更新。</p>
        <button class="primary-action" type="submit" :disabled="busy">
          <span v-if="busy" class="spinner spinner-sm" aria-hidden="true"></span>
          {{ busy ? '正在验证…' : '验证并继续' }}
          <AppIcon v-if="!busy" name="arrow" :size="18"/>
        </button>
      </form>
    </section>
    <aside class="access-help">
      <h3>在哪里找到设置码？</h3>
      <div class="hint-row">
        <AppIcon name="server" />
        <div>
          <h4>飞牛、群晖或其他 NAS</h4>
          <p>在文件管理中打开映射的数据目录，复制 <code>data.db.setup-code</code> 的内容。</p>
        </div>
      </div>
      <div class="hint-row">
        <AppIcon name="terminal" />
        <div>
          <h4>Docker 容器终端</h4>
          <p>使用默认数据目录时，在容器内执行</p>
          <code class="command" dir="ltr">cat /var/lib/lvyou-smsweb/data.db.setup-code</code>
        </div>
      </div>
      <p class="note">本机部署或自定义数据库路径时，请查看启动日志中的文件位置。请勿向他人发送设置码。</p>
    </aside>
  </div>
</template>

<style scoped>
.access-panel {
  margin: clamp(38px, 10vh, 128px) auto 0;
  max-width: 926px;
  display: grid;
  grid-template-columns: 1.08fr 1fr;
  background: var(--bg-card);
  border: 1px solid var(--frame);
  box-shadow: 0 14px 42px rgb(13 38 87 / 8%);
  border-radius: 20px;
  overflow: hidden;
}
.access-form, .access-help { min-width: 0; padding: clamp(26px, 4vw, 42px); }
.access-form h2 { margin: 19px 0 6px; font-size: 24px; }
.access-form p, .access-help p { line-height: 1.75; }
.access-form form { margin-top: 26px; }
.access-form .mark { width: 50px; height: 50px; border-radius: 15px; }
.access-form .primary-action { margin-top: 22px; }
.access-help { display: flex; flex-direction: column; gap: 23px; justify-content: center; background: var(--tip-bg); border-left: 1px solid var(--frame); }
.access-help h3 { font-size: 17px; }
.hint-row { display: flex; gap: 12px; min-width: 0; }
.hint-row > svg { color: var(--ink); flex: none; margin-top: 2px; }
.hint-row h4 { font-size: 14px; margin-bottom: 5px; }
.hint-row code { font-size: 13px; color: var(--ink); overflow-wrap: anywhere; }
.command { display: block; margin-top: 9px; background: var(--bg-card); padding: 10px 12px; border: 1px solid var(--frame); border-radius: 8px; user-select: all; }
.access-help .note { border-top: 1px solid var(--frame); margin: 0; padding-top: 17px; }
@media (max-width: 760px) {
  .access-panel { margin: 18px auto 0; max-width: 530px; grid-template-columns: minmax(0, 1fr); border-radius: 15px; }
  .access-form, .access-help { padding: 21px; }
  .access-form h2 { margin: 0 0 7px; font-size: 20px; }
  .access-form form { margin-top: 17px; }
  .access-form .mark { display: none; }
  .access-help { gap: 17px; border-left: none; border-top: 1px solid var(--frame); }
  .access-help h3 { font-size: 16px; }
}
</style>
