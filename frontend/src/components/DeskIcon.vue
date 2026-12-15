<script setup>
defineProps({ name: String })
const paths = {
  sms:'M3 5h18v14H3z M3 5l9 8 9-8',
  dial:'M4 3h4l2 5-3 2a15 15 0 0 0 7 7l2-3 5 2v4c0 1-1 2-3 1A19 19 0 0 1 3 6Q2 3 4 3Z',
  ota:'M12 16V3m-6 6 6-6 6 6M3 15v6h18v-6',
  devices:'M3 3h18v7H3z M3 14h18v7H3z M6 6.5h2 M6 17.5h2',
  numbers:'M5 3h9l5 5v13H5z M9 12h6v5H9z',
  alerts:'M4 17h16l-2-4V9a6 6 0 0 0-12 0v4zM10 20q2 2 4 0',
  tasks:'M9 6h12M9 12h12M9 18h12M3 5l1 1 2-2M3 11l1 1 2-2M3 17l1 1 2-2',
  timeline:'M12 7v5l3 2M3 12a9 9 0 1 1 9 9 9 9 0 0 1-9-9',
  backups:'M3 4h18v5H3z M5 9v11h14V9m-9 4h4',
  database:'M4 6a8 3 0 1 0 16 0 8 3 0 1 0-16 0v12a8 3 0 0 0 16 0V6M4 12a8 3 0 0 0 16 0',
  events:'M2 12h5l3-8 4 16 3-8h5',
  push:'M3 18Q4 8 15 9V4l7 8-7 7v-5Q8 13 3 18Z',
  edit:'M3 8h5m4 0h9M3 16h10m4 0h4M8 5h4v6H8zM13 13h4v6h-4z',
  refresh:'M20 10a8 8 0 1 0-.8 6M20 4v6h-6',
  more:'M5 12h.4m6.4 0h.4m6.4 0h.4',
  offline:'M2 2l20 20M2 9q2-2 4-2m4-2q7-1 12 4M5 13q3-3 6-2m5 0 3 2M9 17q3-3 6 0M12 20h.1'
}
paths.calls=paths.dial
paths.inbox=paths.sms
</script>
<template>
  <svg aria-hidden="true" width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" :stroke-width="name==='more'?3:1.7" stroke-linecap="round" stroke-linejoin="round"><path :d="paths[name]"/></svg>
</template>
