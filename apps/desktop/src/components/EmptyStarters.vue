<script setup lang="ts">
// A new session, below the prompt box: starting points picked for this project (its uncommitted
// changes, whether it holds code), the session to continue, and where every other action is.
import { computed, ref, watch } from "vue";
import type { OpenSnapshot } from "../types";
import { canUseTaskRecipes, insertTaskRecipe, projectStarters, type ProjectFacts } from "../taskRecipes";
import { goToSession, recentSession } from "../sessionActions";
import { draftFor } from "../drafts";
import { ui } from "../ui";
import { workspaceGitApi } from "../workspaceGitApi";
import Icon from "./Icon.vue";

const props = defineProps<{ snap: OpenSnapshot }>();

const enabled = computed(() => canUseTaskRecipes(props.snap));
/** Where to pick up: the latest few sessions with something in them. */
const recent = computed(() => props.snap.sessions.filter((s) => recentSession(s, props.snap)).slice(0, 3));
/** The newest session leads the starters as "Continue …", so the likeliest next step is one click. */
const resume = computed(() => recent.value.find((s) => !s.selected) ?? null);
/** The newest chat already has a Continue action. Don't list it twice in Focus. */
const otherRecent = computed(() => recent.value.filter(s => !s.selected && s.id !== resume.value?.id));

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
/** One short list: the chat to continue first, then starting points. */
const starters = computed(() => [...(resume.value ? [{ resume: resume.value }] : []), ...recipes.value.map((recipe) => ({ recipe }))]);
</script>

<template>
  <div class="starters" :class="{ submitting: draftFor(snap).sending }">
    <div class="chips">
        <template v-for="(chip, i) in starters" :key="'resume' in chip ? 'resume' : chip.recipe.id">
          <button v-if="'resume' in chip" class="chip resume" :title="`Open ${chip.resume.title}`" @click="goToSession(chip.resume)">
            <span class="truncate">Continue: {{ chip.resume.title }}</span>
          </button>
          <button
            v-else
            class="chip"
            :style="{ animationDelay: `${i * 35}ms` }"
            :disabled="!enabled"
            :title="chip.recipe.detail"
            @click="insertTaskRecipe(chip.recipe.prompt)"
          >
            {{ chip.recipe.title }}
          </button>
        </template>
    </div>
    <nav v-if="!ui.sidebarOpen && otherRecent.length" class="recent" aria-label="Recent chats">
      <span class="recent-label">Other recent chats</span>
      <button v-for="(s, i) in otherRecent" :key="s.id" class="recent-row" :style="{ animationDelay: `${200 + i * 40}ms` }" :title="s.title" @click="goToSession(s)">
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
/* Children keep their height and the group scrolls: `.chips` sets its own min-height, which would
   otherwise let it shrink under its rows in a short window and lay the tips over the chips. */
.starters > * { flex: none; }
.starters {
  flex: 1.3;
  min-height: 0;
  overflow-y: auto;
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 18px;
  padding: var(--space-xs) var(--space-xl) var(--space-xl);
}
/* Preserve the prompt's position until the conversation appears. */
.starters.submitting { visibility: hidden; }
@media (max-height: 520px) {
  .starters {
    padding-bottom: var(--space-sm);
  }
}
.chips {
  display: flex;
  flex-direction: column;
  align-items: stretch;
  gap: 1px;
  width: min(440px, 100%);
  /* Holds its line while the project is read, so nothing below it jumps. */
  min-height: 32px;
}
/* Over artwork the list gets its own quiet pane, so no line has to compete with the picture. */
.has-backdrop .chips {
  padding: var(--space-xs);
  border-radius: var(--radius-lg);
  background: var(--glass);
  -webkit-backdrop-filter: var(--glass-blur);
  backdrop-filter: var(--glass-blur);
  box-shadow: inset 0 0 0 1px var(--border);
}
.has-backdrop .chips:empty { visibility: hidden; }
.has-backdrop .tips {
  padding: var(--space-xs) var(--space-sm-md);
  border-radius: 999px;
  background: var(--glass);
  -webkit-backdrop-filter: var(--glass-blur);
  backdrop-filter: var(--glass-blur);
}
.chip {
  height: 34px;
  padding: 0 var(--space-md);
  border-radius: var(--radius-sm);
  text-align: left;
  text-shadow: var(--hero-shadow);
  font-size: var(--text-ui);
  color: var(--text-muted);
  animation: rise var(--dur-base) var(--ease) both;
  transition:
    background var(--dur-fast) var(--ease),
    color var(--dur-fast) var(--ease);
}
.chip.resume {
  display: flex;
  align-items: center;
  color: var(--text);
}
.chip:hover:not(:disabled) {
  background: var(--hover);
  color: var(--text);
}
.chip:disabled {
  opacity: var(--disabled);
}
.recent {
  display: flex;
  flex: none;
  flex-direction: column;
  gap: var(--space-xxs);
  width: min(420px, 100%);
  padding: var(--space-sm);
  border-radius: var(--radius-md);
  background: var(--glass-soft);
  -webkit-backdrop-filter: var(--glass-blur);
  backdrop-filter: var(--glass-blur);
  box-shadow: inset 0 0 0 1px var(--border);
  animation: rise var(--dur-slow) 80ms var(--ease) both;
}
.recent-label {
  padding: var(--space-xxs) var(--space-sm) var(--space-xs);
  font-size: var(--text-xs);
  color: var(--text-faint);
}
.recent-row {
  display: flex;
  align-items: center;
  gap: 9px;
  height: 30px;
  padding: 0 var(--space-sm);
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
  animation: rise var(--dur-slow) 80ms var(--ease) both;
}
.tips kbd {
  padding: 1px 5px;
  background: var(--glass-soft);
  box-shadow: inset 0 0 0 1px var(--border-strong);
  font: inherit;
}
@media (prefers-reduced-motion: reduce) {
  .chip, .recent, .tips { animation: none; }
}
</style>
