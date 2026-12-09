<script setup lang="ts">
// The App panel before a private guest runs: whether to share the project, Start, and removing the
// guest's imported disk.
defineProps<{
  starting: boolean;
  removing: boolean;
  /** Another target holds this project's one run. */
  locked: boolean;
  /** This guest has an imported disk that can be deleted. */
  removable: boolean;
}>();
/** Off by default: a snapshot of committed HEAD may include secrets. */
const share = defineModel<boolean>("share", { required: true });
const emit = defineEmits<{ start: []; remove: [] }>();
</script>

<template>
  <div class="start">
    <p class="hint">Start the guest yourself, or ask Dial to run an app here.</p>
    <label class="share">
      <input v-model="share" type="checkbox" :disabled="starting" />
      <span>Share a read-only copy of this project</span>
    </label>
    <p class="hint" :class="{ caution: share }">
      Only your last commit is shared, and anything committed, including secrets like API keys, will be visible in
      the guest. Uncommitted changes are left out.
    </p>
    <div class="actions">
      <button type="button" class="btn btn-primary" :disabled="starting || removing || locked" @click="emit('start')">{{ starting ? "Starting…" : "Start guest" }}</button>
      <button
        v-if="removable"
        type="button"
        class="btn btn-danger"
        :disabled="starting || removing"
        title="Delete this guest's imported disk from Dial's app data (asks first)"
        @click="emit('remove')"
      >
        {{ removing ? "Removing…" : "Remove guest disk" }}
      </button>
    </div>
    <details class="tech">
      <summary>Technical details</summary>
      <p class="hint">
        The shared copy is a read-only snapshot of committed <code>HEAD</code>; local edits are excluded.
      </p>
      <p class="hint">
        If the project has a committed <code>.dial/app.json</code>, run its launcher from the guest disc root:
        <code>python3 -I DIAL-LAUNCH.py .</code> (Windows: <code>py -3 -I DIAL-LAUNCH.py .</code>).
      </p>
    </details>
  </div>
</template>

<style scoped src="./guestParts.css"></style>
<style scoped>
.start {
  display: flex;
  flex-direction: column;
  gap: var(--space-sm);
}
.share {
  display: flex;
  align-items: flex-start;
  gap: var(--space-xs-sm);
  font-size: var(--text-sm);
}
</style>
