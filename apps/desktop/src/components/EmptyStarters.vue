<script setup lang="ts">
// A new session, below the prompt box: starting points picked for this project (its uncommitted
// changes, whether it holds code), the session to continue, and where every other action is.
import { computed, ref, watch } from "vue";
import type { OpenSnapshot } from "../types";
import { canUseTaskRecipes, insertTaskRecipe, projectStarters, type ProjectFacts } from "../taskRecipes";
import { goToSession, recentSession } from "../sessionActions";
import { ui } from "../ui";
import { workspaceGitApi } from "../workspaceGitApi";
import Icon from "./Icon.vue";

const props = defineProps<{ snap: OpenSnapshot }>();

const enabled = computed(() => canUseTaskRecipes(props.snap));
/** Where to pick up: the latest few sessions with something in them. */
const recent = computed(() => props.snap.sessions.filter((s) => recentSession(s, props.snap)).slice(0, 3));
/** The sidebar already lists recent sessions; the card stands in for it only while it's hidden. */
const showRecent = computed(() => !ui.sidebarOpen && recent.value.length > 0);
/** The newest session leads the starters as "Continue …", so the likeliest next step is one click. */
const resume = computed(() => recent.value.find((s) => !s.selected) ?? null);

/** What the project looks like, read once per project; `null` until then, so the starters appear
 *  once instead of reordering under the pointer. */
const facts = ref<ProjectFacts | null>(null);
watch(
  () => props.snap.workspace.root,
  async (root) => {
    facts.value = null;
    const [status, entries] = await Promise.all([
      workspaceGitApi.status(root).catch(() => null),
      workspaceGitApi.list("", root, false).catch(() => null),
    ]);
    if (root !== props.snap.workspace.root) return;
    facts.value = { changed: status?.files?.length ?? 0, entries: entries?.map((e) => e.name) ?? null };
  },
  { immediate: true },
);
const recipes = computed(() => (facts.value ? projectStarters(facts.value).slice(0, resume.value ? 3 : 4) : []));
</script>

<template>
  <div class="starters">
    <div class="chips">
      <button v-if="resume" class="chip resume" :title="`Open ${resume.title}`" @click="goToSession(resume)">
        <Icon name="chat" :size="12" /> <span class="truncate">Continue: {{ resume.title }}</span>
      </button>
      <button
        v-for="(s, i) in recipes"
        :key="s.id"
        class="chip"
        :style="{ animationDelay: `${i * 35}ms` }"
        :disabled="!enabled"
        :title="s.detail"
        @click="insertTaskRecipe(s.prompt)"
      >
        {{ s.title }}
      </button>
    </div>
    <nav v-if="showRecent" class="recent" aria-label="Recent sessions">
      <span class="recent-label">Pick up where you left off</span>
      <button v-for="(s, i) in recent" :key="s.id" class="recent-row" :style="{ animationDelay: `${200 + i * 40}ms` }" :title="s.title" @click="goToSession(s)">
        <Icon name="chat" :size="13" />
        <span class="truncate">{{ s.title }}</span>
        <span class="meta">{{ s.meta.split(" · ")[0] }}</span>
      </button>
    </nav>
    <span class="tips">Press <kbd>{{ snap.platform === "macos" ? "⌘K" : "Ctrl+K" }}</kbd> for every action</span>
  </div>
</template>

<style scoped>
/* Takes a little more of the spare height than the title above the prompt box, so the group sits
   just above the window's centre. */
.starters {
  flex: 1.3;
  min-height: 0;
  overflow-y: auto;
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 18px;
  padding: 4px var(--space-xl) var(--space-xl);
}
@media (max-height: 520px) {
  .starters {
    padding-bottom: 8px;
  }
}
.chips {
  display: flex;
  flex-wrap: wrap;
  justify-content: center;
  gap: 8px;
  max-width: var(--content);
  /* Holds its line while the project is read, so nothing below it jumps. */
  min-height: 32px;
}
.chip {
  height: 32px;
  padding: 0 14px;
  border-radius: 999px;
  background: var(--glass-soft);
  -webkit-backdrop-filter: var(--glass-blur);
  backdrop-filter: var(--glass-blur);
  box-shadow: inset 0 0 0 1px var(--border-strong);
  font-size: var(--text-base);
  color: var(--text-muted);
  animation: rise 360ms var(--ease) both;
  transition:
    background 120ms var(--ease),
    color 120ms var(--ease),
    box-shadow 120ms var(--ease),
    transform 120ms var(--ease);
}
.chip.resume {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  max-width: 260px;
  color: var(--text);
}
.chip:hover:not(:disabled) {
  background: var(--hover);
  color: var(--text);
  box-shadow: inset 0 0 0 1px color-mix(in srgb, var(--accent) 55%, transparent);
  transform: translateY(-1px);
}
.chip:active:not(:disabled) {
  transform: scale(0.97);
}
.chip:disabled {
  opacity: 0.45;
}
.recent {
  display: flex;
  flex: none;
  flex-direction: column;
  gap: 2px;
  width: min(420px, 100%);
  padding: 8px;
  border-radius: var(--radius-md);
  background: var(--glass-soft);
  -webkit-backdrop-filter: var(--glass-blur);
  backdrop-filter: var(--glass-blur);
  box-shadow: inset 0 0 0 1px var(--border);
  animation: rise 360ms 160ms var(--ease) both;
}
.recent-label {
  padding: 2px 8px 4px;
  font-size: var(--text-xs);
  color: var(--text-faint);
}
.recent-row {
  display: flex;
  align-items: center;
  gap: 9px;
  height: 30px;
  padding: 0 8px;
  border-radius: var(--radius-sm);
  font-size: var(--text-base);
  color: var(--text-muted);
  text-align: left;
}
.recent-row span.truncate {
  flex: 1;
  min-width: 0;
}
.recent-row .meta {
  flex: none;
  font-size: var(--text-xs);
  color: var(--text-faint);
}
.recent-row:hover {
  background: var(--hover);
  color: var(--text);
}
.tips {
  font-size: var(--text-xs);
  color: var(--text-faint);
  text-shadow: var(--hero-shadow);
  animation: rise 420ms 260ms var(--ease) both;
}
.tips kbd {
  padding: 1px 5px;
  border-radius: 4px;
  background: var(--glass-soft);
  box-shadow: inset 0 0 0 1px var(--border-strong);
  font: inherit;
}
@media (prefers-reduced-motion: reduce) {
  .chip, .recent, .tips { animation: none; }
}
</style>
