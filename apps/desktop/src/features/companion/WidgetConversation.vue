<script setup lang="ts">
import { computed, ref, watch } from 'vue';
import Icon from "../../components/Icon.vue";
import { createMarkdownStream } from "../../markdown";
import { awaitingAnswer, extractLinks, imageSourceLabel, type ImageResult, type Live } from './widgetTransport';

const { live, text, evidence } = defineProps<{
  live: Live;
  text: string;
  evidence: ImageResult | null;
  evidenceFailed: boolean;
  sending: boolean;
  stopping: boolean;
}>();
const emit = defineEmits<{
  editTranscript: [];
  openExternal: [url: string];
  status: [message: string];
  preview: [image: { url: string; label: string; detail?: string }];
  imageError: [];
  approve: [id: string, decision: 'allow' | 'deny'];
  open: [];
  answer: [choice: string];
}>();

const asking = computed(() => awaitingAnswer(live));
const replyBox = ref<HTMLElement>();
const renderMarkdown = createMarkdownStream();
const htmlParts = computed(() => (text ? renderMarkdown(text, live.working) : []));
const links = computed(() => extractLinks(text));
const evidenceLabel = computed(() => imageSourceLabel(evidence, live.image));
const evidenceDetail = computed(() => evidence?.path || live.image || '');

watch(() => text, () => {
  const box = replyBox.value;
  if (!box) return;
  if (!live.working) box.scrollTop = 0;
  else if (box.scrollHeight - box.scrollTop - box.clientHeight < 64) box.scrollTop = box.scrollHeight;
}, { flush: 'post' });

function onReplyClick(event: MouseEvent) {
  const target = event.target as HTMLElement | null;
  const anchor = target?.closest('a[href]') as HTMLAnchorElement | null;
  if (!anchor) return;
  const href = anchor.getAttribute('href') ?? '';
  event.preventDefault();
  if (/^https?:\/\//i.test(href)) emit('openExternal', href);
  else emit('status', 'Open in Dial to view local files.');
}
</script>

<template>
  <div v-if="live.speechPreview && live.hearingId != null && !live.wakeWord" class="voice-transcript">
    <div class="voice-phrase" role="status"><strong>Draft · sends automatically:</strong> {{ live.speechPreview }}</div>
  </div>
  <div v-else-if="live.transcript" class="voice-transcript">
    <div class="voice-phrase" role="log" aria-label="Voice transcript">
      <strong>You said:</strong> {{ live.transcript }}
    </div>
    <button v-if="!live.question && !live.approval" type="button" class="voice-edit" :disabled="stopping"
      title="Stop voice and add the transcript to your draft"
      @click="emit('editTranscript')"
    >Edit in composer</button>
  </div>
  <div v-if="text || live.image" ref="replyBox" class="reply" tabindex="0" @click="onReplyClick">
    <div v-if="htmlParts.length" class="prose widget-prose" aria-label="Companion reply" aria-live="polite">
      <div v-for="(html, index) in htmlParts" :key="index" class="markdown-part" v-html="html" />
    </div>

    <div v-if="links.length" class="sources" aria-label="Links in reply">
      <button v-for="item in links" :key="item.url" type="button" class="source-chip"
        :title="item.url" @click.stop="emit('openExternal', item.url)">
        <Icon name="link" :size="11" class="source-icon" />
        <span class="source-label">{{ item.label }}</span>
        <span v-if="item.label !== item.host" class="source-host">{{ item.host }}</span>
        <Icon name="external" :size="10" class="source-ext" />
      </button>
    </div>

    <figure v-if="evidence" class="evidence">
      <button type="button" class="evidence-frame"
        :title="evidenceDetail ? `Preview ${evidenceDetail}` : 'Preview image'"
        @click.stop="emit('preview', { url: evidence.url, label: evidenceLabel, detail: evidenceDetail })"
      >
        <img :src="evidence.url" :alt="evidenceLabel" @error="emit('imageError')" />
      </button>
      <figcaption class="evidence-meta" :title="evidenceDetail || evidenceLabel">
        <Icon name="image" :size="11" class="evidence-icon" />
        <span class="evidence-name">{{ evidenceLabel }}</span>
        <span v-if="evidenceDetail && evidenceDetail !== evidenceLabel" class="evidence-path">{{ evidenceDetail }}</span>
      </figcaption>
    </figure>
    <p v-else-if="evidenceFailed" class="evidence-error">
      Could not load image ({{ evidenceLabel }}).
    </p>
  </div>

  <div v-else class="reply empty">
    <span v-if="!live.working">Ask anything or talk through what you’re working on.</span>
  </div>

  <slot />

  <div v-if="live.approval" class="prompt" role="alert">
    <p :title="live.approval.summary">
      <strong>Allow {{ live.approval.tool }}?</strong> {{ live.approval.summary }}
    </p>
    <div class="prompt-actions">
      <button type="button" class="btn btn-primary" @click="emit('approve', live.approval!.id, 'allow')">Allow</button>
      <button type="button" class="btn btn-secondary" @click="emit('approve', live.approval!.id, 'deny')">Deny</button>
    </div>
  </div>
  <div v-else-if="live.question" class="question-prompt">
    <p class="ask" :title="live.question.text">
      <span>{{ live.question.text }}</span>
      <button v-if="!live.question.answerable" type="button" class="inline-link" @click="emit('open')">Answer in Dial</button>
    </p>
    <div v-if="asking && live.question.options.length" class="answer-options" aria-label="Suggested answers" role="group">
      <button v-for="option in live.question.options" :key="option" type="button" class="btn btn-secondary" :disabled="sending" @click="emit('answer', option)">{{ option }}</button>
    </div>
  </div>
</template>

<style scoped>
.widget:has(.widget-cafe) .reply { background: color-mix(in srgb, var(--surface) 84%, transparent); }

.reply {
  flex: 1;
  min-height: 0;
  overflow-y: auto;
  overflow-x: hidden;
  padding: 14px 12px;
  border-radius: 14px;
  background: color-mix(in srgb, var(--surface) 52%, transparent);
  user-select: text;
}

.voice-transcript {
  flex: none;
  display: flex;
  align-items: start;
  gap: var(--space-sm);
  padding: 7px 10px;
  border: 1px solid var(--border);
  border-radius: var(--radius-md);
  font-size: var(--text-sm);
  color: var(--text);
}

.voice-phrase {
  flex: 1;
  min-width: 0;
  max-height: 66px;
  overflow-y: auto;
  overflow-wrap: anywhere;
  user-select: text;
}

.voice-phrase strong { color: var(--text-faint); font-weight: 600; }

.voice-edit {
  flex: none;
  padding: var(--space-xxs) var(--space-xs-sm);
  border: 1px solid var(--border);
  border-radius: var(--radius-sm);
  background: var(--surface);
  color: var(--text);
  font-size: var(--text-xs);
  cursor: pointer;
}

.voice-edit:hover:not(:disabled) { background: var(--hover); }

.reply.empty {
  display: grid;
  place-items: center;
  text-align: center;
  color: var(--text-faint);
  font-size: var(--text-sm);
  padding: var(--space-lg);
}

.widget-prose { font-size: var(--text-md); line-height: 1.58; color: var(--text); overflow-wrap: anywhere; }

.widget-prose :deep(p) { margin: 0 0 var(--space-sm); }

.widget-prose :deep(p:last-child) { margin-bottom: 0; }

.widget-prose :deep(ul),
.widget-prose :deep(ol) { margin: var(--space-xs) 0 var(--space-sm); padding-left: 18px; }

.widget-prose :deep(li) { margin: var(--space-xxs) 0; }

.widget-prose :deep(a) {
  color: var(--accent);
  text-decoration: underline;
  text-decoration-color: color-mix(in srgb, var(--accent) 45%, transparent);
  text-underline-offset: 2px;
  cursor: pointer;
}

.widget-prose :deep(a:hover) { color: var(--accent-hover); text-decoration-color: currentColor; }

.widget-prose :deep(code) {
  font-family: var(--font-mono);
  font-size: var(--text-xs);
  color: var(--code-inline);
  background: var(--bubble);
  padding: 1px 4px;
  border-radius: 4px;
}

.widget-prose :deep(pre) {
  margin: var(--space-xs-sm) 0;
  padding: var(--space-sm) var(--space-sm-md);
  border-radius: var(--radius-sm);
  background: var(--bubble);
  border: 1px solid var(--border);
  overflow-x: auto;
}

.widget-prose :deep(pre code) { padding: 0; background: none; }

.widget-prose :deep(blockquote) {
  margin: var(--space-xs-sm) 0;
  padding-left: var(--space-sm-md);
  border-left: 2px solid var(--border-strong);
  color: var(--text-muted);
}

.sources {
  display: flex;
  flex-wrap: wrap;
  gap: 5px;
  margin-top: var(--space-sm-md);
  padding-top: var(--space-sm);
  border-top: 1px solid var(--border);
}

.source-chip {
  display: inline-flex;
  align-items: center;
  gap: var(--space-xs);
  max-width: 100%;
  padding: 3px 8px;
  border-radius: 999px;
  border: 1px solid var(--border-strong);
  background: var(--bg);
  color: var(--text);
  font-size: var(--text-xs);
  line-height: 1.3;
  transition: background-color var(--dur-fast) var(--ease), border-color var(--dur-fast) var(--ease);
}

.source-chip:hover {
  background: var(--hover);
  border-color: color-mix(in srgb, var(--accent) 55%, var(--border-strong));
}

.source-icon { flex: none; color: var(--accent); }

.source-label, .source-host, .evidence-name, .evidence-path {
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}

.source-label { font-weight: 500; max-width: 170px; }

.source-host { color: var(--text-faint); max-width: 110px; }

.source-ext, .evidence-icon { flex: none; color: var(--text-faint); }

.evidence {
  margin: var(--space-sm-md) 0 0;
  border-radius: var(--radius-sm);
  border: 1px solid var(--border);
  background: var(--bg);
  overflow: hidden;
}

.evidence-frame, .evidence-frame img { display: block; width: 100%; }
.evidence-frame { padding: var(--space-xs-sm); cursor: zoom-in; background: transparent; }

.evidence-frame img { max-height: 168px; object-fit: contain; border-radius: 5px; }

.evidence-meta {
  display: flex;
  align-items: center;
  gap: 5px;
  padding: 5px 8px;
  border-top: 1px solid var(--border);
  font-size: var(--text-xs);
  color: var(--text-muted);
  min-width: 0;
}

.evidence-name { flex: none; font-weight: 500; color: var(--text); max-width: 160px; }

.evidence-path {
  flex: 1;
  min-width: 0;
  color: var(--text-faint);
  font-family: var(--font-mono);
  font-size: var(--text-xs);
}

.evidence-error { margin: var(--space-sm) 0 0; font-size: var(--text-xs); color: var(--danger); }

.prompt, .ask { flex: none; display: flex; gap: var(--space-sm); }
.prompt {
  align-items: center;
  padding: var(--space-sm) var(--space-sm-md);
  border-radius: var(--radius-md);
  background: color-mix(in srgb, var(--accent) 10%, var(--surface));
  border: 1px solid color-mix(in srgb, var(--accent) 35%, var(--border));
}

.prompt p {
  flex: 1;
  min-width: 0;
  margin: 0;
  font-size: var(--text-sm);
  line-height: 1.35;
  display: -webkit-box;
  -webkit-line-clamp: 2;
  line-clamp: 2;
  -webkit-box-orient: vertical;
  overflow: hidden;
}

.prompt-actions { flex: none; display: flex; gap: 5px; }

.ask {
  align-items: baseline;
  justify-content: space-between;
  margin: 0;
  padding: var(--space-xs-sm) var(--space-sm-md);
  border-radius: var(--radius-sm);
  background: var(--surface);
  border: 1px solid var(--border);
  font-size: var(--text-sm);
  color: var(--text-muted);
}

.answer-options {
  display: flex;
  flex-wrap: wrap;
  gap: var(--space-xs);
  max-height: calc(2 * var(--control-height) + var(--space-xs));
  overflow: auto;
}
.answer-options .btn {
  max-width: 100%;
  min-height: var(--control-height);
  height: auto;
  white-space: normal;
  overflow-wrap: anywhere;
}

.question-prompt { flex: none; }
</style>
<style scoped src="./widgetControls.css"></style>
