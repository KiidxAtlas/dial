// Where the open question is drawn. Composer owns the card and its answer; the conversation offers a
// place inside the work, and the card moves there with whatever was already typed.
import { computed, ref, shallowRef } from 'vue';
import { questionOwner } from './questionDrafts';
import type { OpenSnapshot } from './types';

export const questionPlace = shallowRef<{ key: string; el: HTMLElement } | null>(null);

export const questionKey = (snap: OpenSnapshot) => snap.question ? `${questionOwner(snap)}:${snap.question.id}` : null;

/** Below this height the card would push its own work off screen. */
const tall = globalThis.matchMedia?.('(min-height: 600px)');
const roomy = ref(tall?.matches ?? false);
tall?.addEventListener('change', event => { roomy.value = event.matches; });
export const questionInline = computed(() => roomy.value);
