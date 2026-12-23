// The file under the pointer or keyboard focus. Every chip and call for that file lights up with
// it, so a turn's summary visibly connects to the work that produced it.
import { ref } from 'vue';

export const linkedPath = ref<string | null>(null);
