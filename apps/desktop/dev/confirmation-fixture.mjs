import { watch } from 'vue';

export async function answerConfirmation(t, server, answer) {
  const { confirmation } = await server.ssrLoadModule('/src/confirmation.ts');
  t.after(watch(confirmation, prompt => { if (prompt) prompt.finish(answer(prompt)); }));
}
