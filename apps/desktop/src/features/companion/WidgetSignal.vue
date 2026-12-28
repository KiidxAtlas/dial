<script setup lang="ts">
defineProps<{ unread?: boolean; attention?: boolean }>();
</script>

<template>
  <span class="signal" :class="{ unread, attention }" aria-hidden="true"><i /><i /><i /><i /><i /></span>
</template>

<style scoped>
.signal {
  flex: none;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  gap: 2px;
  width: 24px;
  height: 24px;
  border-radius: 50%;
  color: var(--accent);
  position: relative;
}
.signal i { width: 2.5px; height: 5px; border-radius: 4px; background: currentColor; }
.signal i:nth-child(2) { height: 12px; animation-delay: -0.35s; }
.signal i:nth-child(3) { height: 18px; animation-delay: -0.2s; }
.signal i:nth-child(4) { height: 10px; animation-delay: -0.05s; }
.signal.unread::after, .signal.attention::after {
  content: ''; position: absolute; top: 0; right: -2px; width: 6px; height: 6px;
  border-radius: 50%; background: var(--success); box-shadow: 0 0 0 2px var(--surface);
}
.signal.attention::after { background: var(--danger); }
@media (prefers-reduced-motion: no-preference) {
  .working .signal:not(.attention) i { animation-name: breathe; animation-duration: .7s; animation-iteration-count: infinite; animation-direction: alternate; }
}
@keyframes breathe { to { transform: scaleY(.52); } }
</style>
