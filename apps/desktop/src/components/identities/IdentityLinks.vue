<script setup lang="ts">
// The site links an Identity has internalized: their card on the editor's overview and the
// full-size pane behind it, where a link's title, usage and saved text are edited.
import { ref, watch } from "vue";
import { openUrl } from "@tauri-apps/plugin-opener";
import { showToast } from "../../bridge";
import { formatBytes, identityApi, loadIdentity, refreshIdentities, type IdentityLinkFull } from "../../identities";
import { leftGroup } from "./leftGroup";
import Icon from "../Icon.vue";

const props = defineProps<{
  id: string;
  links: IdentityLinkFull[];
  /** Which of the two to show; neither while another section is open full size. */
  view: "card" | "pane" | null;
}>();
const emit = defineEmits<{ open: [] }>();

const linkField = ref<HTMLInputElement | null>(null);
const newLinkUrl = ref("");
const newLinkTitle = ref("");
const newLinkUsage = ref("");
const addingLink = ref(false);
const fetchingLinkId = ref<string | null>(null);
const expandedLinkId = ref<string | null>(null);
const linkDrafts = ref<Record<string, { title: string; usage: string; content: string }>>({});
const linkSent = ref<Record<string, { text: string; bytes: number }>>({});

watch(
  () => props.links,
  (links) => {
    const next: Record<string, { title: string; usage: string; content: string }> = {};
    for (const l of links) next[l.id] = { title: l.title, usage: l.usage, content: l.content };
    linkDrafts.value = next;
    // What the model receives can differ from the saved snapshot: page chrome and repeats are
    // removed and long links share the excerpt budget. Show the exact sent text.
    const id = props.id;
    identityApi
      .linkExcerpts(id)
      .then((sent) => {
        if (id !== props.id) return;
        linkSent.value = Object.fromEntries(sent.map(({ id, text }) => [id, { text, bytes: new TextEncoder().encode(text).length }]));
      })
      .catch(() => {
        if (id === props.id) linkSent.value = {};
      });
  },
  { immediate: true },
);

async function addLink() {
  const url = newLinkUrl.value.trim();
  if (!url || addingLink.value) return;
  addingLink.value = true;
  try {
    const added = await identityApi.addLink(props.id, url, {
      title: newLinkTitle.value.trim() || undefined,
      usage: newLinkUsage.value.trim() || undefined,
      fetchNow: true,
    });
    newLinkUrl.value = "";
    newLinkTitle.value = "";
    newLinkUsage.value = "";
    await loadIdentity(props.id);
    await refreshIdentities();
    if (added.fetchError) {
      showToast(`Link saved, but fetch failed: ${added.fetchError}`);
    } else {
      showToast(`Internalized ${added.title || added.url}`);
    }
  } catch (error) {
    showToast(String(error));
  } finally {
    addingLink.value = false;
  }
}

async function refetchLink(link: IdentityLinkFull) {
  if (fetchingLinkId.value) return;
  fetchingLinkId.value = link.id;
  try {
    const updated = await identityApi.fetchLink(props.id, link.id);
    await loadIdentity(props.id);
    if (updated.fetchError) showToast(`Fetch failed: ${updated.fetchError}`);
    else showToast("Link content updated");
  } catch (error) {
    showToast(String(error));
  } finally {
    fetchingLinkId.value = null;
  }
}

const savingLinkId = ref<string | null>(null);

function linkChanged(link: IdentityLinkFull): boolean {
  const draft = linkDrafts.value[link.id];
  return !!draft && (draft.title !== link.title || draft.usage !== link.usage || draft.content !== link.content);
}

async function saveLink(link: IdentityLinkFull) {
  const draft = linkDrafts.value[link.id];
  if (!draft || savingLinkId.value === link.id) return;
  savingLinkId.value = link.id;
  try {
    await identityApi.updateLink(props.id, link.id, {
      title: draft.title,
      usage: draft.usage,
      content: draft.content,
    });
    await loadIdentity(props.id);
    showToast("Link saved");
  } catch (error) {
    showToast(String(error));
  } finally {
    savingLinkId.value = null;
  }
}

function saveLinkOnLeave(event: FocusEvent, link: IdentityLinkFull) {
  if (leftGroup(event) && linkChanged(link)) void saveLink(link);
}

async function removeLink(link: IdentityLinkFull) {
  try {
    await identityApi.removeLink(props.id, link.id);
    if (expandedLinkId.value === link.id) expandedLinkId.value = null;
    await loadIdentity(props.id);
    await refreshIdentities();
  } catch (error) {
    showToast(String(error));
  }
}

/** Open the pane with one link's fields showing. */
function openLink(id: string) {
  expandedLinkId.value = id;
  emit("open");
}

/** The links card's "Add & internalize": submit a pasted URL, or put the cursor where one goes. */
function addLinkFromCard() {
  if (newLinkUrl.value.trim()) void addLink();
  else linkField.value?.focus();
}

/** Typing a URL and clicking away adds it, as pressing Return does. */
function addLinkOnLeave(event: FocusEvent) {
  if (leftGroup(event) && newLinkUrl.value.trim()) void addLink();
}

watch(() => props.id, () => (expandedLinkId.value = null));
</script>

<template>
  <section v-if="view === 'card'" class="card" :class="{ live: addingLink }" aria-label="Site links">
    <header class="card-head">
      <Icon name="globe" :size="13" />
      <span class="card-title">Site links</span>
      <span class="card-hint">fetched &amp; kept</span>
      <button type="button" class="card-open" title="Open links full size" aria-label="Open links full size" @click="emit('open')">
        <Icon name="expand" :size="12" />
      </button>
    </header>
    <div class="card-items">
      <div v-for="link in links" :key="link.id" class="card-item">
        <div class="card-item-top">
          <Icon name="link" :size="12" class="item-icon" />
          <button type="button" class="card-item-col" title="Edit title, usage and content" @click="openLink(link.id)">
            <strong class="truncate">{{ link.title || link.url }}</strong>
            <span class="mono truncate">{{ link.url.replace(/^https?:\/\//, "") }}</span>
          </button>
          <button type="button" class="card-x" title="Remove link" aria-label="Remove link" @click="removeLink(link)">
            <Icon name="cross" :size="11" />
          </button>
        </div>
        <span v-if="fetchingLinkId === link.id" class="status-badge"><span class="spin" /> Fetching…</span>
        <button v-else-if="link.fetchError" type="button" class="status-badge err" :title="`${link.fetchError} · click to retry`" @click="refetchLink(link)">Fetch failed · Retry</button>
        <span v-else-if="link.contentBytes > 0" class="status-badge ok"><Icon name="check" :size="10" /> Internalized · {{ formatBytes(link.contentBytes) }}</span>
        <button v-else type="button" class="status-badge" @click="refetchLink(link)">Not fetched · Fetch</button>
      </div>
      <div v-if="addingLink" class="card-item">
        <div class="card-item-top">
          <Icon name="link" :size="12" class="item-icon" />
          <span class="card-item-col"><span class="mono truncate">{{ newLinkUrl.replace(/^https?:\/\//, "") }}</span></span>
        </div>
        <span class="status-badge"><span class="spin" /> Fetching…</span>
      </div>
      <form class="card-url" @submit.prevent="addLink" @focusout="addLinkOnLeave">
        <input
          ref="linkField"
          v-model="newLinkUrl"
          class="card-url-input"
          placeholder="Paste a docs URL…"
          aria-label="Site URL to internalize"
          :disabled="addingLink"
        />
      </form>
    </div>
    <footer class="card-foot">
      <span>{{ links.some((l) => l.contentBytes > 0) ? "text kept on disk" : links.length ? `${links.length} ${links.length === 1 ? "link" : "links"}` : "none yet" }}</span>
      <button type="button" class="card-add" :disabled="addingLink" @click="addLinkFromCard">
        <Icon name="plus" :size="11" /> Add &amp; internalize
      </button>
    </footer>
  </section>

  <section v-else-if="view === 'pane'" class="pane">
    <div class="pane-head">
      <div class="pane-copy">
        <strong>Internalized site links</strong>
        <span>Add documentation or reference URLs. Dial fetches and stores the page text so the agent internalizes it along with your usage guidance.</span>
      </div>
    </div>

    <form class="add-card" @submit.prevent="addLink" @focusout="addLinkOnLeave">
      <div class="form-row">
        <input
          v-model="newLinkUrl"
          class="field-input flex-2"
          placeholder="https://docs.example.com/guide"
          aria-label="Site URL"
          :disabled="addingLink"
        />
        <input
          v-model="newLinkTitle"
          class="field-input flex-1"
          placeholder="Title (optional)"
          aria-label="Link title"
          :disabled="addingLink"
        />
      </div>
      <div class="form-row">
        <input
          v-model="newLinkUsage"
          class="field-input flex-2"
          placeholder="How should the agent utilize this site? (e.g. Follow these component APIs & design tokens)"
          aria-label="How to utilize this site"
          :disabled="addingLink"
        />
        <button type="submit" class="btn btn-primary" :disabled="addingLink || !newLinkUrl.trim()">
          <Icon name="globe" :size="13" /> {{ addingLink ? "Fetching…" : "Add & internalize" }}
        </button>
      </div>
    </form>

    <div v-if="!links.length" class="empty-box muted">
      <Icon name="globe" :size="22" />
      <strong>No site links yet</strong>
      <span>Paste a URL above to fetch and internalize its content for this Identity.</span>
    </div>

    <div v-else class="card-list">
      <div v-for="link in links" :key="link.id" class="item-card">
        <div class="item-top">
          <Icon name="link" :size="14" class="item-icon" />
          <div class="item-title-col">
            <strong class="truncate">{{ link.title || link.url }}</strong>
            <button type="button" class="url-link truncate" @click="openUrl(link.url).catch(() => {})">
              {{ link.url }}
            </button>
          </div>
          <span v-if="link.fetchError" class="status-badge err" :title="link.fetchError">Fetch failed</span>
          <span v-else-if="link.contentBytes > 0" class="status-badge ok" title="Saved snapshot · text sent to the model each turn">Internalized · {{ formatBytes(link.contentBytes) }}<template v-if="linkSent[link.id]"> · sends {{ formatBytes(linkSent[link.id].bytes) }}</template></span>
          <span v-else class="status-badge">Not fetched</span>
          <button
            type="button"
            class="btn btn-secondary btn-xs"
            :disabled="fetchingLinkId === link.id"
            @click="refetchLink(link)"
          >
            <Icon name="refresh" :size="11" /> {{ fetchingLinkId === link.id ? "Fetching…" : "Re-fetch" }}
          </button>
          <button
            type="button"
            class="btn btn-secondary btn-xs"
            @click="expandedLinkId = expandedLinkId === link.id ? null : link.id"
          >
            {{ expandedLinkId === link.id ? "Hide" : "Edit" }}
          </button>
          <button type="button" class="icon-btn danger" title="Remove link" aria-label="Remove link" @click="removeLink(link)">
            <Icon name="trash" :size="14" />
          </button>
        </div>
        <p v-if="link.usage && expandedLinkId !== link.id" class="usage-line">{{ link.usage }}</p>
        <div v-if="expandedLinkId === link.id && linkDrafts[link.id]" class="expand-box" @focusout="saveLinkOnLeave($event, link)">
          <div class="form-row">
            <input v-model="linkDrafts[link.id].title" class="field-input flex-1" placeholder="Title" />
            <input v-model="linkDrafts[link.id].usage" class="field-input flex-2" placeholder="How should the agent utilize this site?" />
          </div>
          <label class="sent-label" :for="`link-content-${link.id}`">Saved snapshot · edit to change what is sent</label>
          <textarea
            :id="`link-content-${link.id}`"
            v-model="linkDrafts[link.id].content"
            class="mini-area"
            rows="7"
            placeholder="Internalized page content (fetched automatically, or paste/edit directly)…"
          />
          <details v-if="linkSent[link.id]" class="sent-preview">
            <summary>Sent to the model each turn · {{ formatBytes(linkSent[link.id].bytes) }}</summary>
            <pre class="mini-area sent-text">{{ linkSent[link.id].text || "Nothing: the snapshot is empty after cleanup." }}</pre>
          </details>
          <div class="expand-actions">
            <button type="button" class="btn btn-primary btn-xs" :disabled="!linkChanged(link) || savingLinkId === link.id" @click="saveLink(link)">{{ savingLinkId === link.id ? "Saving…" : linkChanged(link) ? "Save link" : "Saved" }}</button>
          </div>
        </div>
      </div>
    </div>
  </section>
</template>

<style scoped src="./editorParts.css"></style>
<style scoped>
.status-badge {
  display: inline-flex;
  align-items: center;
  gap: var(--space-xs);
}
.spin {
  width: 9px;
  height: 9px;
  border-radius: 50%;
  border: 1.5px solid currentColor;
  border-right-color: transparent;
  animation: spin 0.8s linear infinite;
}
.card-url { flex: none; }
.card-url-input {
  width: 100%;
  height: 30px;
  padding: 0 9px;
  border-radius: 3px;
  border: 1.5px dashed color-mix(in srgb, var(--ink) 35%, transparent);
  background: transparent;
  color: var(--text);
  font-size: var(--text-sm);
  outline: none;
}
.card-url-input::placeholder { font-style: italic; color: var(--text-faint); }
.card-url-input:focus { border-style: solid; border-color: var(--id-accent); background: var(--bg); }
.item-icon { flex: none; color: color-mix(in srgb, var(--id-accent), var(--ink) var(--glyph-shade)); }
.item-title-col {
  flex: 1;
  min-width: 0;
  display: flex;
  flex-direction: column;
  gap: 1px;
}
.item-title-col strong { font-size: 13px; font-weight: 500; }
.url-link {
  text-align: left;
  font-size: 11.5px;
  color: var(--text-faint);
}
.url-link:hover { color: var(--accent); text-decoration: underline; }
.status-badge {
  flex: none;
  font: 700 11px / 1.3 var(--font-label);
  padding: 3px 9px;
  border-radius: 999px;
  background: var(--hover);
  color: var(--text-faint);
}
.status-badge.ok {
  background: color-mix(in srgb, var(--success) 22%, transparent);
  color: var(--text);
}
.status-badge.err {
  background: color-mix(in srgb, #ef4444 15%, transparent);
  color: #ef4444;
}
.usage-line {
  margin: 0;
  font-size: 12px;
  color: var(--text-muted);
  padding-left: 22px;
}
.sent-label { font-size: 11px; color: var(--text-muted); }
.sent-preview > summary { cursor: pointer; font-size: 11px; color: var(--text-muted); }
.sent-text { max-height: 240px; margin: var(--space-xs-sm) 0 0; overflow: auto; white-space: pre-wrap; }
</style>
