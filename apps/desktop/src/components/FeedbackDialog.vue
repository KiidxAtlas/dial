<script setup lang="ts">
import { computed, ref, watch } from "vue";
import { feedbackApi, openExternal, showToast } from "../bridge";
import {
  DISCORD_INVITE_URL,
  FEEDBACK_CAMPAIGN,
  SENTIMENT_OPTIONS,
  closeFeedbackPrompt,
  feedbackPrompt,
  formatFeedbackForClipboard,
  markFeedbackPromptHandled,
} from "../feedbackPrompt";
import { copyText } from "../sessionActions";
import { updates } from "../updates";
import Icon from "./Icon.vue";

const dialog = ref<HTMLDialogElement>();
const sentiment = ref("");
const improve = ref("");
const contact = ref("");
const submitting = ref(false);
const submitted = ref(false);
const error = ref("");

const canSubmit = computed(
  () => !submitting.value && (!!sentiment.value || improve.value.trim().length > 0),
);

function resetForm() {
  sentiment.value = "";
  improve.value = "";
  contact.value = "";
  submitting.value = false;
  submitted.value = false;
  error.value = "";
}

watch(
  () => feedbackPrompt.open,
  (open) => {
    if (!open) {
      dialog.value?.close();
      return;
    }
    resetForm();
    if (!dialog.value?.open) dialog.value?.showModal();
  },
  { flush: "post" },
);

function toggleSentiment(id: string) {
  sentiment.value = sentiment.value === id ? "" : id;
}

function dismiss() {
  if (submitting.value) return;
  closeFeedbackPrompt();
}

function joinDiscord() {
  openExternal(DISCORD_INVITE_URL);
}

function onTextareaKeydown(event: KeyboardEvent) {
  if ((event.metaKey || event.ctrlKey) && event.key === "Enter" && canSubmit.value) {
    event.preventDefault();
    void submit();
  }
}

async function copyFallback() {
  const text = formatFeedbackForClipboard({
    sentiment: sentiment.value,
    focusAreas: [],
    improve: improve.value,
    workingWell: "",
    contact: contact.value,
    appVersion: updates.appVersion,
  });
  await copyText(text, "Feedback copied — paste it in Discord anytime");
}

async function submit() {
  if (!canSubmit.value) return;
  submitting.value = true;
  error.value = "";
  try {
    await feedbackApi.submit({
      campaign: feedbackPrompt.manual ? "manual" : FEEDBACK_CAMPAIGN,
      sentiment: sentiment.value || undefined,
      focusAreas: [],
      improve: improve.value,
      contact: contact.value || undefined,
    });
    markFeedbackPromptHandled();
    submitted.value = true;
    showToast("Feedback sent — thank you!");
  } catch (err) {
    error.value = typeof err === "string" ? err : err instanceof Error ? err.message : String(err);
  } finally {
    submitting.value = false;
  }
}
</script>

<template>
  <dialog
    ref="dialog"
    class="feedback-dialog"
    aria-labelledby="feedback-title"
    aria-describedby="feedback-subtitle"
    @cancel.prevent="dismiss"
    @keydown.stop
  >
    <template v-if="feedbackPrompt.open">
      <header class="dialog-head">
        <div>
          <h2 id="feedback-title">
            {{ submitted ? "Thanks for sharing" : "Help improve Dial" }}
          </h2>
          <p id="feedback-subtitle">
            <template v-if="submitted">
              We read every note — it goes straight into what we fix and build next.
            </template>
            <template v-else>
              Your feedback, optional contact, app version and platform go to the Dial team’s private Discord channel.
            </template>
          </p>
        </div>
        <button
          class="icon-btn"
          type="button"
          aria-label="Close"
          :disabled="submitting"
          @click="dismiss"
        >
          <Icon name="cross" :size="14" />
        </button>
      </header>

      <div v-if="submitted" class="done">
        <footer class="foot">
          <button class="btn btn-secondary" type="button" @click="joinDiscord">
            Join Discord <Icon name="external" :size="13" />
          </button>
          <button class="btn btn-primary" type="button" @click="dismiss">Done</button>
        </footer>
      </div>

      <form v-else class="body" @submit.prevent="submit">
        <div class="field">
          <span id="feedback-mood-label" class="field-label">What do you think of Dial?</span>
          <div class="mood-bar" role="group" aria-labelledby="feedback-mood-label">
            <button
              v-for="option in SENTIMENT_OPTIONS"
              :key="option.id"
              type="button"
              class="mood"
              :class="{ active: sentiment === option.id }"
              :aria-pressed="sentiment === option.id"
              @click="toggleSentiment(option.id)"
            >
              {{ option.label }}
            </button>
          </div>
        </div>

        <div class="field">
          <label class="field-label" for="feedback-improve">What should we improve?</label>
          <textarea
            id="feedback-improve"
            v-model="improve"
            rows="4"
            maxlength="4000"
            placeholder="Bugs, rough edges, missing features, or what’s working well…"
            autofocus
            @keydown="onTextareaKeydown"
          />
        </div>

        <input
          v-model="contact"
          type="text"
          maxlength="200"
          aria-label="Email or Discord handle (optional)"
          placeholder="Email or Discord handle (optional, if you’d like a reply)"
        />

        <div v-if="error" class="error-box" role="alert">
          <span>Couldn’t send: {{ error }}</span>
          <button class="copy-btn" type="button" @click="copyFallback">
            <Icon name="copy" :size="12" /> Copy
          </button>
        </div>

        <footer class="foot">
          <button class="btn btn-secondary" type="button" @click="joinDiscord">
            Join Discord <Icon name="external" :size="13" />
          </button>
          <button class="btn btn-primary" type="submit" :disabled="!canSubmit">
            {{ submitting ? "Sending…" : "Send feedback" }}
          </button>
        </footer>
      </form>
    </template>
  </dialog>
</template>

<style scoped>
.feedback-dialog {
  margin: auto;
  width: min(440px, 92vw);
  max-height: 90vh;
  padding: var(--space-lg-xl);
  background: var(--surface);
  color: var(--text);
  border: 1px solid var(--border);
  border-radius: var(--radius-lg);
  box-shadow: var(--shadow-pop);
  overflow: auto;
}
.feedback-dialog[open] {
  display: flex;
  flex-direction: column;
  gap: var(--space-md);
}
.feedback-dialog::backdrop {
  background: var(--scrim);
}
.body,
.done {
  display: flex;
  flex-direction: column;
  gap: var(--space-md);
}
.field {
  display: flex;
  flex-direction: column;
  gap: var(--space-xs-sm);
}
.field-label {
  font-size: var(--text-sm);
  font-weight: 500;
  color: var(--text);
}
.mood-bar {
  display: grid;
  grid-template-columns: repeat(4, 1fr);
  gap: 2px;
  padding: 3px;
  border-radius: var(--radius-md);
  background: var(--bg);
  border: 1px solid var(--border);
}
.mood {
  padding: 6px 4px;
  border-radius: calc(var(--radius-md) - 2px);
  color: var(--text-muted);
  font-size: var(--text-xs);
  font-weight: 500;
  line-height: 1.2;
  text-align: center;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
  transition: background var(--dur-fast) var(--ease), color var(--dur-fast) var(--ease), box-shadow var(--dur-fast) var(--ease);
}
.mood:hover,
.mood:focus-visible {
  color: var(--text);
}
.mood.active {
  background: var(--surface);
  color: var(--text);
  box-shadow: var(--shadow-lift), inset 0 0 0 1px var(--border-strong);
}
textarea,
input[type="text"] {
  width: 100%;
  box-sizing: border-box;
  padding: var(--space-sm-md) var(--space-md);
  border-radius: var(--radius-md);
  border: 1px solid var(--border);
  background: var(--bg);
  color: var(--text);
  font: inherit;
  font-size: var(--text-sm);
  line-height: 1.45;
  transition: border-color var(--dur-fast) var(--ease);
}
textarea {
  resize: vertical;
  min-height: 96px;
}
input[type="text"] {
  padding: var(--space-sm) var(--space-md);
  font-size: var(--text-xs);
}
textarea::placeholder,
input[type="text"]::placeholder {
  color: var(--text-faint);
}
textarea:focus,
input[type="text"]:focus {
  outline: none;
  border-color: var(--focus-border);
}
.error-box {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: var(--space-sm);
  padding: var(--space-xs-sm) var(--space-sm-md);
  border-radius: var(--radius-md);
  background: color-mix(in srgb, var(--danger) 10%, var(--bg));
  color: var(--danger);
  font-size: var(--text-xs);
}
.copy-btn {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  padding: 3px 8px;
  border-radius: var(--radius-sm);
  color: var(--danger);
  font-size: var(--text-xs);
  font-weight: 500;
  flex: none;
}
.copy-btn:hover,
.copy-btn:focus-visible {
  background: color-mix(in srgb, var(--danger) 14%, transparent);
}
.foot {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: var(--space-md);
  padding-top: var(--space-xs);
}
@media (max-width: 400px) {
  .mood-bar {
    grid-template-columns: repeat(2, 1fr);
  }
}
</style>
