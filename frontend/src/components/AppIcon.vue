<script>
// All icons share the same 24-unit grid. Labels live on the surrounding link or button.
const paths = {
  lock: 'M7 10V7a5 5 0 1 1 10 0v3M6 10h12a2 2 0 0 1 2 2v7a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2v-7a2 2 0 0 1 2-2ZM12 14v3',
  hidden: 'M3 3l18 18M10 5.3a10 10 0 0 1 2-.2c6 0 10 6.9 10 6.9a21 21 0 0 1-3.2 4M6.2 7.2A21 21 0 0 0 2 12s4 6.9 10 6.9a10 10 0 0 0 4.7-1.2M9.9 9.9a3 3 0 0 0 4.2 4.2',
  arrow: 'M4 12h16m-6-6 6 6-6 6',
  copy: 'M8 10a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v9a2 2 0 0 1-2 2h-9a2 2 0 0 1-2-2zM5 16a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2',
  key: 'M16 3a5 5 0 1 1-2.1 9.5L10.5 16H8v3H5v2H2v-4L11.5 7.5A5 5 0 0 1 16 3ZM17 7h.1',
  terminal: 'M5 4h14a3 3 0 0 1 3 3v10a3 3 0 0 1-3 3H5a3 3 0 0 1-3-3V7a3 3 0 0 1 3-3ZM6 9l3 3-3 3m6 0h5',
  server: 'M5 3h14a2 2 0 0 1 2 2v3a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2Zm0 11h14a2 2 0 0 1 2 2v3a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-3a2 2 0 0 1 2-2ZM7 6.5h.5M7 17.5h.5',
  check: 'M4 12l5 5L20 6',
  devices: 'M8 5V2m8 3V2M8 22v-3m8 3v-3M5 8H2m3 8H2m20-8h-3m3 8h-3M8 5h8a3 3 0 0 1 3 3v8a3 3 0 0 1-3 3H8a3 3 0 0 1-3-3V8a3 3 0 0 1 3-3ZM9 9h6v6H9z',
  numbers: 'M7.5 2.5h6L19 8v11a2.5 2.5 0 0 1-2.5 2.5h-9A2.5 2.5 0 0 1 5 19V5a2.5 2.5 0 0 1 2.5-2.5ZM9 10.5h6v7H9zM9 14h6m-3 0v3.5',
  inbox: 'M5 4.5h14a3 3 0 0 1 3 3v9a3 3 0 0 1-3 3H5a3 3 0 0 1-3-3v-9a3 3 0 0 1 3-3ZM3 7l7.7 5.6a2.2 2.2 0 0 0 2.6 0L21 7',
  events: 'M2 12h4.5L10 3.5l4 17 3.5-8.5H22',
  push: 'M12 10a2 2 0 1 1 0 4 2 2 0 0 1 0-4Zm0 4v7m-4.2-4.8a6 6 0 0 1 0-8.4m8.4 0a6 6 0 0 1 0 8.4M5 19a10 10 0 0 1 0-14m14 0a10 10 0 0 1 0 14',
  operations: 'M21 5H11M5 5H3m18 7h-2M13 12H3m18 7H11m-6 0H3M11 5a3 3 0 1 1-6 0 3 3 0 1 1 6 0Zm8 7a3 3 0 1 1-6 0 3 3 0 1 1 6 0Zm-8 7a3 3 0 1 1-6 0 3 3 0 1 1 6 0Z',
  chart: 'M3 3v18h18M7 15l4-5 4 3 5-7',
  bell: 'M18 8a6 6 0 0 0-12 0c0 7-3 7-3 9h18c0-2-3-2-3-9m-8 12a2 2 0 0 0 4 0',
  tasks: 'M5 6l1.5 1.5L9 5m-4 7 1.5 1.5L9 11m-4 7 1.5 1.5L9 17m4-11h7m-7 6h7m-7 6h7',
  archive: 'M4 9v11h16V9M3 4h18v5H3zm6 9h6',
  database: 'M4 6a8 3 0 1 0 16 0A8 3 0 1 0 4 6Zm0 0v12a8 3 0 1 0 16 0V6M4 12a8 3 0 1 0 16 0',
  clock: 'M22 12A10 10 0 1 1 2 12a10 10 0 0 1 20 0Zm-10-5v5l3 2',
  scan: 'M3 8V5a2 2 0 0 1 2-2h3m8 0h3a2 2 0 0 1 2 2v3m0 8v3a2 2 0 0 1-2 2h-3m-8 0H5a2 2 0 0 1-2-2v-3M3 12h18',
  refresh: 'M20.5 9A9 9 0 0 0 5.6 5.6L3 9m0-5v5h5m-4.5 6a9 9 0 0 0 14.9 3.4L21 15m0 5v-5h-5',
  exit: 'M10 3H5a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h5m-1-9h12m-5-5 5 5-5 5',
  settings: 'M10 2h4l.8 2.7 2.1 1.2 2.8-.6 2 3.4-2 2.1v2.4l2 2.1-2 3.4-2.8-.6-2.1 1.2L14 22h-4l-.8-2.7-2.1-1.2-2.8.6-2-3.4 2-2.1v-2.4l-2-2.1 2-3.4 2.8.6 2.1-1.2zM15.5 12a3.5 3.5 0 1 1-7 0 3.5 3.5 0 1 1 7 0Z',
  sun: 'M16.5 12a4.5 4.5 0 1 1-9 0 4.5 4.5 0 1 1 9 0ZM12 2v2m0 16v2M2 12h2m16 0h2M5 5l1.4 1.4m11.2 11.2L19 19M5 19l1.4-1.4M17.6 6.4 19 5',
  moon: 'M21 14.1A9.3 9.3 0 0 1 9.9 3 9.3 9.3 0 1 0 21 14.1Z',
  back: 'M20 12H4m7-7-7 7 7 7',
  online: 'M21.5 12a9.5 9.5 0 1 1-19 0 9.5 9.5 0 1 1 19 0ZM8 12l2.7 2.7 5.5-5.5',
  offline: 'M21.5 12a9.5 9.5 0 1 1-19 0 9.5 9.5 0 1 1 19 0ZM8 12h8',
  detail: 'M2 12s3.6-7 10-7 10 7 10 7-3.6 7-10 7S2 12 2 12Zm13 0a3 3 0 1 1-6 0 3 3 0 1 1 6 0Z',
  edit: 'm4 15 11.5-11.5a2.8 2.8 0 0 1 4 4L8 19l-5 1zM13.5 5.5l4 4M13 21h8',
  group: 'M3 5a2 2 0 0 1 2-2h7l8.3 8.3a2.5 2.5 0 0 1 0 3.5l-5.5 5.5a2.5 2.5 0 0 1-3.5 0L3 12zM9 8a1 1 0 1 1-2 0 1 1 0 0 1 2 0Z',
  delete: 'M3 6h18m-12 0V4a1.5 1.5 0 0 1 1.5-1.5h3A1.5 1.5 0 0 1 15 4v2M5 6l1 13a2 2 0 0 0 2 2h8a2 2 0 0 0 2-2l1-13m-9 4v7m4-7v7',
  send: 'M22 2 11 13M22 2l-7 20-4-9-9-4z'
}
</script>

<script setup>
defineProps({
  name: { type: String, required: true, validator: name => Object.hasOwn(paths, name) },
  size: { type: Number, default: 20 }
})
</script>

<template>
  <svg :width="size" :height="size" viewBox="0 0 24 24" fill="none" stroke="currentColor"
    stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true" focusable="false">
    <path :d="paths[name]" />
  </svg>
</template>
