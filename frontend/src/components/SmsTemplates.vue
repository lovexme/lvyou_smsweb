<template>
  <section class="templates" aria-label="常用短信模板">
    <div class="template-row">
      <strong>常用模板 · {{ items.length }}/{{ TEMPLATE_LIMIT }}</strong>
      <button v-if="index === null" class="toolbar-btn" type="button"
        :disabled="unavailable || items.length >= TEMPLATE_LIMIT" @click="edit(-1)">新建模板</button>
    </div>
    <p>按账号保存在本浏览器，退出后仍保留。共享设备上的其他人可能读取，请勿保存敏感内容。</p>
    <template v-if="index === null">
      <p v-if="!items.length && !unavailable">新建常用短语，选用时追加到短信末尾，不会自动发送。</p>
      <ul v-else-if="items.length" class="template-list">
        <li v-for="(item, i) in items" :key="item.name" class="template-row">
          <button class="template-preview" type="button" :aria-expanded="preview === i"
            @click="preview = preview === i ? null : i">
            <strong>{{ item.name }}</strong>
            <span :class="{ clipped: preview !== i }">{{ item.body }}</span>
          </button>
          <div class="actions">
            <button type="button" class="toolbar-btn primary" :disabled="sending" @click="insert(item)">
              {{ content ? '追加' : '插入' }}
            </button>
            <button type="button" class="toolbar-btn" @click="edit(i)">修改</button>
            <button type="button" class="toolbar-btn danger" @click="remove(i)">删除</button>
          </div>
        </li>
      </ul>
    </template>
    <form v-else class="editor" @submit.prevent="save">
      <input ref="nameInput" v-model="name" class="form-input" placeholder="模板名称（最多 24 字）"
        aria-label="模板名称" autocomplete="off" />
      <textarea v-model="body" class="form-textarea-full" rows="3"
        aria-label="模板正文" placeholder="输入常用短信正文" autocomplete="off"></textarea>
      <div class="template-row">
        <div class="actions">
          <span :class="{ problem: textLength(body) > SMS_LIMIT }">{{ textLength(body) }}/{{ SMS_LIMIT }}</span>
          <button v-if="content && !body && index === -1" type="button" class="toolbar-btn"
            @click="body = content">复制当前正文</button>
        </div>
        <div class="actions">
          <button type="button" class="toolbar-btn" @click="cancel">取消</button>
          <button type="submit" class="toolbar-btn primary">保存模板</button>
        </div>
      </div>
    </form>
    <p v-if="error" role="alert" class="problem">{{ error }}</p>
  </section>
</template>

<script setup>
import { nextTick, ref } from 'vue'
import { useDialogStore } from '../stores'
import { TEMPLATE_LIMIT, SMS_LIMIT, appendTemplate, readTemplates, textLength, writeTemplates } from '../utils/smsTemplates.js'

const props = defineProps({
  user: { type: String, required: true },
  content: { type: String, required: true },
  sending: Boolean
})
const emit = defineEmits(['insert'])
const dialog = useDialogStore()
const items = ref([])
const preview = ref(null)
const index = ref(null)
const name = ref('')
const body = ref('')
const nameInput = ref(null)
const error = ref('')
let unavailable = false

try {
  items.value = readTemplates(localStorage, props.user)
} catch {
  unavailable = true
  error.value = '无法读取本地模板。请检查浏览器存储权限或已保存的数据，原有数据未更改。'
}

function edit(i) {
  error.value = ''
  index.value = i
  name.value = items.value[i]?.name ?? ''
  body.value = items.value[i]?.body ?? ''
  nextTick(() => nameInput.value?.focus())
}

function cancel() {
  error.value = ''
  index.value = null
  name.value = ''
  body.value = ''
}

function commit(next) {
  try {
    items.value = writeTemplates(localStorage, props.user, items.value, next)
    preview.value = null
    cancel()
  } catch (e) {
    error.value = e instanceof DOMException ? '写入失败，请检查浏览器存储权限和剩余空间' : e.message
  }
}

function save() {
  const next = items.value.slice()
  next[index.value === -1 ? next.length : index.value] = { name: name.value, body: body.value }
  commit(next)
}

async function remove(i) {
  const item = items.value[i]
  const confirmed = await dialog.confirm({
    title: '删除模板？',
    message: '将从本浏览器删除「' + item.name + '」，此操作无法撤销。',
    confirmText: '删除',
    danger: true
  })
  if (confirmed && items.value[i] === item) commit(items.value.filter((_, j) => j !== i))
}

function insert(item) {
  if (props.sending) return
  try {
    emit('insert', appendTemplate(props.content, item.body))
  } catch (e) {
    error.value = e.message
  }
}
</script>

<style scoped>
.templates { display:grid; grid-template-columns:minmax(0,1fr); gap:9px; padding:12px; border:1px solid var(--border); border-radius:var(--radius-md); margin-bottom:12px; font-size:13px; color:var(--text-primary) }
.templates p,.template-preview span { margin:0; font-size:12px; line-height:1.6; color:var(--text-muted) }
.template-row,.actions { display:flex; align-items:center; gap:6px; flex-wrap:wrap }
.template-row { justify-content:space-between }
.template-list { list-style:none; margin:0; padding:0; max-height:300px; overflow:auto }
.template-list li { padding:8px 0; border-top:1px solid var(--border) }
.template-preview { flex:1 1 160px; min-width:0; color:inherit; text-align:left; background:none; padding:0; border:0; font:inherit; cursor:pointer; overflow-wrap:anywhere }
.template-preview span { display:block; white-space:pre-wrap }
.template-preview .clipped { white-space:nowrap; overflow:hidden; text-overflow:ellipsis }
.editor { display:grid; gap:8px; grid-template-columns:minmax(0,1fr) }
.editor textarea { font-family:inherit }
.toolbar-btn { padding:7px 10px }
.templates .primary { background:var(--primary); color:var(--on-primary); border-color:transparent }
.templates .problem { color:var(--danger) }
@media(max-width:640px) {
  .templates .toolbar-btn { min-height:40px }
  .template-preview { flex-basis:100% }
  .template-list .actions { margin-left:auto }
}
</style>
