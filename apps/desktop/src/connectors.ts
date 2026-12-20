import { engineCall, type SessionScope } from "./engineTools";

export interface ConnectorRow {
  id: string;
  origin: string;
  state: string;
  title?: string;
  summary?: string;
  tags?: string[];
  details?: string[];
  deny_selector?: string;
}

interface ConnectorRule {
  index: number;
  tool: string;
  effect: string;
  saved: boolean;
  paths: string[];
  command_prefix: string[];
}

export interface ConnectorReview {
  session_id: string;
  rules: ConnectorRule[];
}

export async function reviewConnectors(root: string, scope: SessionScope): Promise<ConnectorReview> {
  if (!scope.sessionId) throw new Error("Open a chat to review connector permissions.");
  const review = await engineCall<ConnectorReview>("list_permission_rules", { review_session: scope.sessionId }, root, scope);
  if (review?.session_id !== scope.sessionId || !Array.isArray(review.rules)) throw new Error("Refresh to review this chat’s rules.");
  return review;
}

export function connectorBlock(row: ConnectorRow, review: ConnectorReview | null) {
  const selector = row.deny_selector;
  if (!selector || !review) return undefined;
  return review.rules.find(rule => rule.effect === "deny" && rule.tool.endsWith("*") &&
    rule.tool.startsWith("mcp__") && selector.startsWith(rule.tool.slice(0, -1)));
}

// Categories are presentation metadata for Dial's curated catalog only. A remote
// listing or custom server with the same name is not necessarily the same app.
const categories = new Map([
  ["Developer", ["nuxt", "git", "graphify", "github", "context7", "sentry", "vercel", "supabase", "neon", "netlify", "cloudflare", "grafana", "honeycomb", "incident-io", "launchdarkly", "gitlab", "postman", "buildkite", "railway", "prisma", "sanity", "jam"]],
  ["Analytics", ["posthog", "amplitude", "mixpanel", "hex"]],
  ["Web", ["playwright", "puppeteer", "fetch", "brave-search", "apify"]],
  ["Workspace", ["filesystem", "notion", "slack", "memory", "linear", "atlassian", "monday", "clickup", "airtable", "dropbox", "todoist", "coda", "granola", "fireflies", "cal-com", "egnyte"]],
  ["Automation", ["zapier", "make"]],
  ["Business", ["stripe", "paypal", "square", "intercom", "attio", "close", "klaviyo", "mailchimp", "mercury", "ramp", "polar"]],
  ["Design", ["canva", "webflow", "miro", "framer", "wix"]],
]);

export function connectorCategory(row: ConnectorRow): string {
  if (row.origin !== "curated") return "";
  return [...categories].find(([, ids]) => ids.includes(row.id))?.[0] ?? "Utilities";
}

/** A curated hosted connector: saving it and signing in through the browser is the whole setup. */
export function oneClick(row: ConnectorRow): boolean {
  return row.origin === "curated" && !!row.tags?.includes("OAuth sign-in");
}

export function matchesConnector(row: ConnectorRow, query: string): boolean {
  const needle = query.trim().toLowerCase();
  return [row.id, row.title, row.summary, connectorCategory(row), ...(row.tags ?? [])]
    .some(value => value?.toLowerCase().includes(needle));
}

// Never interpolate catalog descriptions, commands or arbitrary config keys into a draft.
export function mentionable(row: ConnectorRow): boolean {
  return row.origin === "installed" && row.state === "enabled" && /^[\w.-]+$/.test(row.id);
}

export function connectorPrompt(id: string, inline = false): string {
  const reference = `the \`${id}\` MCP connector`;
  return inline ? `${reference} ` : `Use ${reference}: `;
}
