<script setup lang="ts">
// The way in: say what to make, and Dial takes it from parts to checked firmware.
import { ref } from 'vue';
import { goalPrompt } from '../../boardConsole';
import { addToPrompt } from '../../workspace';

const props = defineProps<{ board: { name: string; port: string; abilities: string[] } | null }>();
const goal = ref('');
function plan() {
  if (!goal.value.trim()) return;
  addToPrompt(goalPrompt(goal.value, props.board));
  goal.value = '';
}
function ideas() {
  const b = props.board;
  addToPrompt(`What are the most interesting things I can make with ${b ? `my ${b.name} (${b.port})${b.abilities.length ? `? It has: ${b.abilities.join(', ')}` : ''}` : 'a small microcontroller board'}? Suggest a few projects with the parts and wiring each needs, then offer to build one.`);
}
</script>

<template>
  <form class="goal" @submit.prevent="plan">
    <label>What do you want to make?
      <input v-model="goal" type="text" maxlength="500" autocomplete="off" placeholder="A plant monitor that warns me when the soil is dry" />
    </label>
    <div class="actions">
      <button type="submit" class="primary" :disabled="!goal.trim()">Plan it with Dial</button>
      <button type="button" @click="ideas">Give me ideas</button>
    </div>
    <small>Adds a request to your chat for you to send. Dial lists parts, shows the wiring, then writes, uploads and checks the firmware.</small>
  </form>
</template>

<style scoped src="./boardBase.css"></style>
<style scoped>
.goal { display: grid; gap: var(--space-sm); padding: var(--space-md); border: 1px solid var(--border); border-radius: var(--radius-md); background: var(--surface); }
.goal label { color: var(--text-strong); font-size: var(--text-base); font-weight: 600; } .goal input { font-weight: 400; background: var(--bg); }
</style>
