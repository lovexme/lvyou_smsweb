<template>
  <section class="led">
    <div class="row">
      <h4>LED 熄灯时段</h4>
      <button type="button" class="btn-cancel btn-sm" :disabled="!!state.busy" @click="request()">
        {{ state.busy === 'read' ? '读取中…' : state.current ? '重新读取' : '读取时段' }}
      </button>
    </div>
    <p>按设备当地时间控制 WiFi 和 SIM 指示灯，故障灯不受影响。</p>
    <p v-if="state.error" role="alert">{{ state.error }}</p>
    <template v-if="state.current">
      <p role="status">{{ state.message }} · {{ describe(state.current) }}</p>
      <div class="row">
        <label>开始<input v-model="state.start" :disabled="!!state.busy" type="time" class="form-input"></label>
        <label>结束<input v-model="state.end" :disabled="!!state.busy" type="time" class="form-input"></label>
        <button class="btn-confirm btn-sm" type="button" :disabled="!canSave" @click="request(true)">
          {{ state.busy === 'save' ? '确认中…' : '保存时段' }}
        </button>
      </div>
      <p v-if="changed">待保存 · {{ describe(state) }}</p>
    </template>
  </section>
</template>

<script setup>
import { onBeforeUnmount } from 'vue'
import { api, errText } from '../api/client'
import { useDialogStore } from '../stores/dialog'
import { ledSchedule, describe } from './useLedSchedule.js'

const props = defineProps({ device: { type: Object, required: true } })
const { state, changed, canSave, request, close } = ledSchedule(props.device, api, useDialogStore().confirm, errText)
onBeforeUnmount(close)
</script>

<style scoped>
.led { display:grid; gap:10px; border-top:1px solid var(--border); padding-top:16px; }
.row { display:flex; align-items:center; justify-content:space-between; flex-wrap:wrap; gap:10px; }
h4 { margin:0; font-size:14px; }
p, label { margin:0; font-size:13px; color:var(--text-secondary); line-height:1.6; }
label { display:flex; align-items:center; gap:6px; white-space:nowrap; }
input.form-input { width:auto; max-width:145px; }
p[role=alert] { color:var(--danger); }
p[role=status] { color:var(--primary); }
</style>
