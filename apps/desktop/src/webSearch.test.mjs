import assert from "node:assert/strict";
import test from "node:test";
import { researchEvidence, searchRoute, sourceLink } from './webSearch.ts';

test('research collects distinct destinations in receipt order, without attributing failures or losing fragments', () => {
  const hit = (provider, cached, ...urls) => ({state: 'succeeded', target: 'HTTP', search: {provider, cached, results: urls.map(url => ({url}))}});
  const failed = {...hit('exa', false, 'https://failed.org'), state: 'failed'};
  assert.equal(researchEvidence([failed]), null);
  const view = researchEvidence([failed, hit('brave', true, 'https://A.org', 'file:///bad'), hit('exa', false, 'https://a.org/', 'https://a.org/#4')]);
  assert.equal(view.label, '2 sources · brave · Exa · Partly cached');
  assert.equal(view.poweredByExa, false);
  assert.equal(researchEvidence([hit('exa', true, 'https://example.org')]).poweredByExa, true);
  assert.equal(researchEvidence([hit('exa', false, 'file:///bad')]).poweredByExa, false);
  assert.deepEqual(view.rows.map(r => [r.url, r.provider]), [['https://a.org/', 'brave'], ['https://a.org/#4', 'exa']]);
  assert.deepEqual(view.queries, ['HTTP']);
  const abbreviated = { ...hit('exa', false, 'https://a.org'), input: { caption: 'arguments', text: '{"query":"HTTP status codes"}' } };
  assert.equal(researchEvidence([abbreviated]).rows[0].query, 'HTTP status codes');
  const nested = { ...hit('antigravity', false, 'https://a.org'), input: { caption: 'arguments', text: '{"input":{"query":"Nested provider query"}}' } };
  assert.equal(researchEvidence([nested]).rows[0].query, 'Nested provider query');
  const seed = { ...abbreviated, input: { caption: 'arguments', text: JSON.stringify({intent:'similar', query:'https://example.org/path\nHTTP retries'}) } };
  assert.deepEqual(researchEvidence([seed]).queries, ['HTTP retries']);
  assert.equal(researchEvidence([seed]).rows[0].query, 'HTTP retries');
  assert.deepEqual(researchEvidence([{...seed, input: undefined, target:'https://example.org/path'}]).queries, []);
  assert.equal(researchEvidence([hit(null, false)]).label, '0 sources');
});

test('branch origin follows the winning passage; a failed check is not outweighed by a successful command', () => {
  const hit = { state: 'succeeded', target: 'routing', search: { provider: null, cached: false,
    intent: 'research', locked: 'axum 0.8.1 · Cargo', results: [
      { url: 'https://docs.rs/axum/', origin: { branch: 'primary', provider: 'exa', cached: true } },
      { url: 'https://github.com/example/', origin: { branch: 'implementations', provider: 'brave', cached: false } },
    ] } };
  const view = researchEvidence([hit, { target: 'build', outcome: 'commandSucceeded', changedPaths: ['src/app.rs'] },
    { target: 'routing', outcome: 'checkFailed', changedPaths: ['src/app.rs'] }]);
  assert.equal(view.poweredByExa, false);
  assert.deepEqual(view.rows.map(r => [r.branch, r.provider, r.cached, r.locked]), [
    ['primary', 'exa', true, hit.search.locked], ['implementations', 'brave', false, hit.search.locked],
  ]);
  assert.deepEqual(view.changes, ['src/app.rs']);
  assert.deepEqual(view.checks, [{ label: 'routing', outcome: 'checkFailed' }]);
});

test("source links identify the actual host and never open credentials or non-web targets", () => {
  assert.equal(sourceLink("HTTPS://Example.org:8080/a?b=c#d").href, "https://example.org:8080/a?b=c#d");
  assert.equal(sourceLink("http://例子.test").host, "xn--fsqu00a.test");
  for (const url of ["javascript:alert(1)", "file:///etc", "//example.org", "https://", "https://trusted.org@other.org", "https://a\nb.org"]) {
    assert.equal(sourceLink(url), null, url);
  }
});

const service = (service, name, over = {}) => ({ service, name, key_saved: false, in_environment: false, ...over });
const free = ["duckduckgo", "startpage"];

test("the search route names what the next search uses", () => {
  const services = [service("exa", "Exa", { key_saved: true }), service("brave", "Brave Search")];
  assert.match(searchRoute("auto", free, services), /^Free search engines/);
  assert.equal(searchRoute("auto", ["exa", ...free], services), "Exa. If it fails, free search engines.");
  assert.equal(searchRoute("", ["exa", "searxng", ...free], services), "Exa, then searxng. If they fail, free search engines.");
  assert.equal(searchRoute(undefined, ["exa", ...free], services), "Exa. If it fails, free search engines.");
});

test("a pinned service without a key says what to do", () => {
  const services = [service("exa", "Exa", { in_environment: true }), service("brave", "Brave Search")];
  assert.match(searchRoute("exa", ["exa", ...free], services), /^Only Exa, chosen/);
  assert.match(searchRoute("brave", ["exa", ...free], services), /no key yet/);
  assert.match(searchRoute("duckduckgo", free, services), /^Only DuckDuckGo/);
  assert.match(searchRoute("exa", ["exa", ...free], services, "https://s.example/?q={query}"), /^Your own search URL/);
});
