<script lang="ts">
// Each Markdown mount is independent. Moving to another link replaces a preview,
// but hovering never dislodges a pinned source.
let active: { close: () => void; pinned: () => boolean } | undefined;
</script>

<script setup lang="ts">
import { nextTick, onBeforeUnmount, ref, watch } from 'vue';
import { linkClaim, claimCheck, type AnswerSource } from '../answerSources';
import { addToPrompt, openEvidencePassage } from '../workspace';
import { runResearch } from '../researchAction';
import Icon from './Icon.vue';

const props = defineProps<{ source: AnswerSource; link: HTMLAnchorElement }>();
const trigger = ref<HTMLButtonElement>();
const card = ref<HTMLElement>();
const open = ref(false);
const pinned = ref(false);
let timer: number | undefined;
const claim = ref('');
function check() {
  if (runResearch(claimCheck(claim.value, props.source))) dismiss();
}
function draft() {
  close();
  addToPrompt(claimCheck(claim.value, props.source));
}
function show() {
  if (active && active.close !== close) {
    if (active.pinned()) return;
    active.close();
  }
  active = { close, pinned: () => pinned.value };
  clearTimeout(timer);
  if (!open.value) claim.value = linkClaim(props.link);
  open.value = true;
}
function close() {
  if (active?.close === close) active = undefined;
  clearTimeout(timer);
  open.value = pinned.value = false;
}
function leave() {
  clearTimeout(timer);
  timer = window.setTimeout(() => {
    if (!pinned.value && !inside(document.activeElement)) close();
  }, 160);
}
function inside(node: Node | null) {
  return props.link.contains(node) || trigger.value?.contains(node) || card.value?.contains(node);
}
function outside(event: Event) {
  if (!inside(event.target as Node)) close();
}
function dismiss() {
  if (card.value?.contains(document.activeElement)) trigger.value?.focus({ preventScroll: true });
  close();
}
function escape(event: KeyboardEvent) {
  if (event.key === 'Escape') {
    event.stopPropagation();
    dismiss();
  }
}
async function toggle(event: MouseEvent) {
  if (pinned.value) return close();
  show();
  pinned.value = true;
  if (event.detail === 0) {
    await nextTick();
    card.value?.querySelector<HTMLElement>(claim.value ? '.edit-check' : 'a')?.focus();
  }
}
const events = new AbortController();
props.link.addEventListener('mouseenter', show, { signal: events.signal });
props.link.addEventListener('mouseleave', leave, { signal: events.signal });
props.link.addEventListener('focus', show, { signal: events.signal });
props.link.addEventListener('blur', leave, { signal: events.signal });
onBeforeUnmount(() => { events.abort(); close(); });
watch(card, (panel, _, cleanup) => {
  if (!panel || !trigger.value) return;
  const button = trigger.value;
  const position = () => {
    const r = button.getBoundingClientRect();
    if (r.top >= innerHeight || r.bottom <= 0 || !r.width) return close();
    const gap = 8;
    const left = Math.max(gap, Math.min(r.left - panel.offsetWidth / 2, innerWidth - panel.offsetWidth - gap));
    const above = r.top - panel.offsetHeight - gap;
    const top = above >= gap ? above : Math.min(r.bottom + gap, innerHeight - panel.offsetHeight - gap);
    Object.assign(panel.style, { top: `${top}px`, left: `${left}px` });
  };
  position();
  const listeners = new AbortController();
  const options = { capture: true, signal: listeners.signal };
  document.addEventListener('pointerdown', outside, options);
  document.addEventListener('focusin', outside, options);
  document.addEventListener('keydown', escape, options);
  document.addEventListener('scroll', position, options);
  window.addEventListener('resize', position, options);
  cleanup(() => listeners.abort());
}, { flush: 'post' });
</script>

<template>
  <button ref="trigger" class="cite-pin" :aria-label="`Pin source from ${source.host}`" :aria-pressed="pinned"
    :aria-expanded="open" :aria-description="open ? [source.title, source.snippet].filter(Boolean).join(' · ') : undefined" @focus="show" @blur="leave" @mouseenter="show" @mouseleave="leave" @click="toggle">
    <Icon name="pin" :size="16" :filled="pinned" />
  </button>
  <Teleport to="body">
    <aside v-if="open" ref="card" class="citation" aria-label="Search result" @mouseenter="show" @mouseleave="leave" @focusout="leave">
      <header>
        <a :href="link.href" :title="link.href" @click.prevent.stop="openEvidencePassage(link.href, source.snippet); dismiss()"><Icon name="globe" :size="14" />{{ source.host }}<Icon name="external" :size="13" /></a>
        <button class="icon-btn" aria-label="Close source" @click="dismiss"><Icon name="cross" :size="16" /></button>
      </header>
      <strong v-if="source.title" dir="auto">{{ source.title }}</strong>
      <p v-if="source.snippet" dir="auto">{{ source.snippet }}</p>
      <p v-else>No search snippet available.</p>
      <footer v-if="claim">
        <span>Claim · Unverified</span>
        <p dir="auto">{{ claim }}</p>
        <div class="check-actions">
          <button class="btn btn-secondary check" type="button" title="Send this claim and source to Dial for verification" @click="check">Check claim</button>
          <button class="s-link edit-check" type="button" aria-label="Draft a claim check" @click="draft">Edit first</button>
        </div>
      </footer>
    </aside>
  </Teleport>
</template>

<style scoped>
.cite-pin { display: inline-grid; vertical-align: middle; margin-inline-start: 2px; color: var(--text-muted); background: var(--surface); }
.cite-pin { width: 22px; height: 22px; border-radius: 50%; place-items: center; }
.cite-pin:is(:hover,:focus-visible,[aria-pressed=true]) { color: var(--text-strong); background: var(--border); }
.citation {
  position: fixed; z-index: 40; width: min(338px, calc(100vw - 16px)); max-height: 45vh; overflow: auto;
  background: var(--raised); border: 1px solid var(--border); box-shadow: var(--shadow-pop); border-radius: 14px;
  padding: 10px 14px 14px; color: var(--text); font: 400 13px/1.45 var(--font-ui); overflow-wrap: anywhere;
  user-select: text; -webkit-user-select: text;
}
.citation header, .citation a { display: flex; gap: 6px; align-items: center; color: var(--text-muted); }
.citation header { justify-content: space-between; margin-bottom: 6px; }
.citation a:hover { text-decoration: underline; }
.citation strong { display: block; color: var(--text-strong); font-size: var(--text-ui); }
.citation p { margin: 5px 0 0; }
footer { margin-top: 10px; padding-top: 10px; border-top: 1px solid var(--border); }
footer span { color: var(--text-muted); font-size: var(--text-xs); font-weight: 500; }
.check-actions { display: flex; align-items: center; gap: var(--space-md); margin-top: var(--space-sm); }
</style>
