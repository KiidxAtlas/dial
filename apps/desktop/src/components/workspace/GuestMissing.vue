<script setup lang="ts">
// The App panel when the chosen guest cannot run yet: what is missing, and how to get it.
import { openExternal } from "../../bridge";
import type { AppMissing, AppRunTarget, AppRunnerState } from "../../appRunner";

defineProps<{
  need: AppMissing | null;
  target: AppRunTarget | null;
  state: AppRunnerState | null;
  /** A start or an import is running. */
  starting: boolean;
  /** Another target holds this project's one run. */
  locked: boolean;
}>();
const emit = defineEmits<{ import: []; refresh: [] }>();
</script>

<template>
  <div class="notice" role="alert">
    <template v-if="need === 'helper'">
      <strong>This build can’t run a virtual Mac.</strong>
      <p>It is missing a part a virtual Mac needs. Use a Dial build that includes macOS guest support.</p>
    </template>
    <template v-else-if="need === 'image' && target === 'macos'">
      <strong>Import a virtual Mac to get started.</strong>
      <p>Choose the prepared virtual Mac folder. Dial copies it and leaves your original unchanged.</p>
    </template>
    <template v-else-if="need === 'image'">
      <strong>Import a guest disk to get started.</strong>
      <p>Choose a bootable disk image. Dial copies it and throws away any changes after each run.</p>
    </template>
    <template v-else>
      <strong>This build can’t run apps in a guest.</strong>
      <p>It does not include the software that runs guests. Use a Dial build that includes it.</p>
    </template>
    <div class="actions">
      <button v-if="need === 'image'" type="button" class="btn btn-primary" :disabled="starting || locked" @click="emit('import')">{{ starting ? 'Importing…' : target === 'macos' ? 'Import virtual Mac…' : 'Import guest disk…' }}</button>
      <button type="button" class="btn btn-secondary" @click="emit('refresh')">Check again</button>
    </div>
    <details class="tech">
      <summary>Technical details</summary>
      <p v-if="need === 'helper'" class="hint">
        A virtual Mac needs Dial’s macOS guest helper, and this build does not include it. Importing a disk cannot fix
        that. Dial won’t switch to QEMU or run the app on your desktop instead.
      </p>
      <p v-else-if="need === 'image' && target === 'macos'" class="hint">
        Dial copies the folder’s guest image into its local app data; nothing is downloaded. The guest also needs the
        companion files from that folder, and macOS will ask for Screen Recording and Accessibility (privacy/TCC)
        permission for the guest helper inside the guest.
      </p>
      <p v-else-if="need === 'image'" class="hint">
        Use a disk built for this machine’s architecture. Raw <code>.raw</code> and <code>.img</code> disks are copied.
        <code>.qcow2</code>, <code>.vmdk</code> and <code>.vdi</code> disks are converted with <code>qemu-img</code>
        when it is installed (bundled, or QEMU from Homebrew, your package manager or Program Files); otherwise
        convert first: <code>qemu-img convert -p -O raw input.qcow2 guest.raw</code>.
        <button type="button" class="btn btn-secondary" @click="openExternal('https://www.qemu.org/download/')">Get QEMU for disk conversion</button>
      </p>
      <p v-else class="hint">
        No usable guest runtime (<code>{{ state?.runtime ?? 'unknown' }}</code>). Use a build packaged with QEMU and
        firmware. Dial won’t run the app on your desktop instead.
      </p>
      <p v-if="state?.message" class="hint">{{ state.message }}</p>
    </details>
  </div>
</template>

<style scoped src="./guestParts.css"></style>
