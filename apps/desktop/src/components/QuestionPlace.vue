<script setup lang="ts">
// Offers the open question a place in the work; Composer moves its card here.
import { onBeforeUnmount, onMounted, ref, watch } from 'vue';
import { questionPlace } from '../questionPlace';

const props = defineProps<{ question: string }>();
const el = ref<HTMLElement | null>(null);
const offer = () => { if (el.value) questionPlace.value = { key: props.question, el: el.value }; };
onMounted(offer);
watch(() => props.question, offer);
// The work can move to another row while the question is open; only withdraw our own offer.
onBeforeUnmount(() => { if (questionPlace.value?.el === el.value) questionPlace.value = null; });
</script>

<template><div ref="el" class="question-place" /></template>
