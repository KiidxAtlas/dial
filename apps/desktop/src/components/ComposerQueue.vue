<script setup lang="ts">
import { computed } from "vue";
import type { OpenSnapshot } from "../types";
import { snapshot } from "../bridge";
import { readyForFollowUp } from "../draftInput";
import { editQueued, moveQueued, queueFor, removeQueued, resumeQueue, sendQueuedNext, steerQueued } from "../queue";
import Icon from "./Icon.vue";

const props = defineProps<{ snap: OpenSnapshot; ready: boolean }>();
const queue = computed(() => queueFor(props.snap));
const queueBusy = computed(() => queue.value.loading || queue.value.saving || queue.value.sending || !!queue.value.stopping);
const queueReady = computed(() => !queueBusy.value && readyForFollowUp(snapshot.value, props.snap));
</script>

<template>
  <section v-if="queue.items.length" class="queue card" aria-label="Follow-up queue">
    <strong>{{ queue.paused ? 'Queue paused' : 'Queued follow-ups' }}</strong>
    <p v-if="queue.recovered" class="faint queue-recovery">Restored after restart. Check the transcript before sending a follow-up that may already have been sent.</p>
    <p v-else class="faint queue-recovery">{{ queue.paused ? 'Check the chat before continuing this queue.' : 'Follow-ups send after this turn while this chat is open. Switching chats pauses the queue.' }}</p>
    <div v-for="(item, i) in queue.items" :key="item.id" class="queue-row">
      <span class="order" aria-hidden="true">{{ i + 1 }}</span>
      <span class="truncate" :title="item.text">{{ item.text || 'File prompt' }}{{ item.attachments.length ? ` · ${item.attachments.length} file${item.attachments.length === 1 ? '' : 's'}` : '' }}</span>
      <template v-if="queue.items.length > 1">
        <button class="icon-btn" title="Send earlier" aria-label="Move queued prompt earlier" :disabled="i === 0 || queueBusy" @click="moveQueued(snap, item.id, -1)"><Icon name="chevronUp" :size="14" /></button>
        <button class="icon-btn" title="Send later" aria-label="Move queued prompt later" :disabled="i === queue.items.length - 1 || queueBusy" @click="moveQueued(snap, item.id, 1)"><Icon name="chevronDown" :size="14" /></button>
      </template>
      <button v-if="snap.turnRunning && item.text && !item.attachments.length" class="icon-btn" title="Send now to the running turn" aria-label="Send queued prompt now" :disabled="queueBusy || snap.connection.state !== 'live'" @click="steerQueued(snap, item.id)"><Icon name="send" :size="14" /></button>
      <button class="icon-btn" title="Edit queued prompt" aria-label="Edit queued prompt" :disabled="queue.saving || queue.sending || !ready" @click="editQueued(snap, item.id)"><Icon name="pencil" :size="14" /></button>
      <button class="icon-btn" title="Remove queued prompt" aria-label="Remove queued prompt" :disabled="queue.saving || queue.sending" @click="removeQueued(snap, item.id)"><Icon name="cross" :size="14" /></button>
    </div>
    <div class="actions" v-if="!snap.turnRunning || queue.paused">
      <button v-if="!snap.turnRunning" class="btn btn-secondary" :disabled="!queueReady" @click="sendQueuedNext(snap)">Send next</button>
      <button v-if="queue.paused && (snap.turnRunning || queue.items.length > 1)" class="btn btn-secondary"
        :disabled="snap.turnRunning ? queueBusy || snap.connection.state !== 'live' : !queueReady"
        @click="resumeQueue(snap)">{{ snap.turnRunning ? 'Resume after this turn' : 'Resume queue' }}</button>
    </div>
  </section>
</template>

<style scoped src="./composerCard.css"></style>
<style scoped>
.queue { max-height: 30vh; overflow-y: auto; }
.queue-recovery { margin: 3px 0 6px; }
.queue-row { display: flex; align-items: center; gap: var(--space-xs-sm); }
.queue-row span { flex: 1; }
.queue-row .order { flex: none; min-width: 2ch; color: var(--text-faint); font-size: var(--text-xs); font-variant-numeric: tabular-nums; }
</style>
