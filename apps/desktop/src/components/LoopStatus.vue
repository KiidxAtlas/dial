<script setup lang="ts">
import { loopStatus, stopLoop } from "../loopMode";
import { focusComposer } from "../ui";
import Icon from "./Icon.vue";

function stop() {
  stopLoop();
  // The button leaves with the loop; keep the keyboard in the chat.
  focusComposer();
}
</script>

<template>
  <section v-if="loopStatus" class="loop-status" aria-label="Loop">
    <Icon name="refresh" :size="14" />
    <div class="details" :title="loopStatus.prompt">
      <!-- The budget may count down each second, so it stays outside the live region. -->
      <span role="status"><strong>Loop {{ loopStatus.state }}</strong> · {{ loopStatus.next }}</span>
      <span class="budget">{{ loopStatus.budget }}<template v-if="loopStatus.condition"> · {{ loopStatus.condition }}</template></span>
    </div>
    <button class="btn btn-secondary" title="End the loop. A turn already running continues." @click="stop">Stop loop</button>
  </section>
</template>

<style scoped>
.loop-status {
  display: flex;
  align-items: center;
  gap: var(--space-xs-sm);
  margin-bottom: 6px;
  padding: 6px 8px 6px 12px;
  border-radius: var(--radius-md);
  background: var(--hover);
  font-size: var(--text-sm);
}
.loop-status > svg, .btn { flex: none; }
.details { display: flex; flex: 1; flex-wrap: wrap; gap: 0 var(--space-md); min-width: 0; overflow-wrap: anywhere; }
.budget { color: var(--text-muted); font-variant-numeric: tabular-nums; }
</style>
