// Plan steps and similar one-line text can carry `code` in backticks. Shared by the plan card in
// the conversation and the Plan tab of the side panel, so both draw it the same way.

/** `text` split on backticks: odd parts were code spans. An unmatched backtick stays literal. */
export function codeParts(text: string): { text: string; code: boolean }[] {
  const parts = text.split("`");
  if (parts.length % 2 === 0) return [{ text, code: false }];
  return parts.map((part, i) => ({ text: part, code: i % 2 === 1 })).filter((p) => p.text);
}
