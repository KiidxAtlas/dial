# Rust same-name assertion audit

**Keep the archive.** The original scan found 86 same-name tests with at least one altered or
removed check expression. Smaller assertion counts often reflect a loop or helper, but
there are also changed requirements and a lost diagnostic check. This is a static comparison
of test source, not a run of either suite or evidence of equal regression detection.

## Follow-up review

The later working tree based on `b803bbe9` yielded 100 candidates (57 fewer,
33 equal and 10 more checks). Each candidate has one row across the
[UI](assertions-ui.md), [clients](assertions-clients.md) and
[engine](assertions-engine.md) reviews. These describe the pre-fix inputs.
The names still matched exactly once each after the fixes (test-span fingerprint
`3460cdc4dbd35592011e2403d1005c7de35101a8df27c82199ea1f52e2255608`).
Classification is not proof of parity: for example, the explicit canonical load
in the alias retry no longer isolates implicit loading.

### Digest regression

In a temporary copy of `b803bbe9`, change `dial_core::hex`'s digit table from
`0123456789abcdef` to `0123456789ABCDEF`. Run `cargo test --offline --locked
--no-fail-fast -p dial-agent -p dial-llm -p dial-storage -p dial-tools --lib --`
with these four filters together:

- `plan_digest_keeps_its_serialized_identity`
- `image_references_reach_both_provider_wire_formats`
- `capped_spool_keeps_head_marker_and_tail_and_hashes_stored_bytes`
- `behavior_check_provenance_does_not_load_dependency_outlines`

All four passed on both clean and faulty code before the fix. With expected
digests computed using `sha2` and independent per-byte lowercase formatting,
all four passed clean and all four failed on the same fault. This is one fault
tested at four boundaries, not four distinct mutations or a full-suite escape.
Production code was unchanged in the checkout.

## Population and comparison

Compared the [reference ZIP](../rust-focused-tests.md#archive-accountability) against the
working tree based on `8ab46875`, not the committed tree. The earlier 13,738 count included
three `#[test] fn {…}` lines inside a project-generation string in `xtask/tests/behavior.rs`.
The lexical scan of 1,426 archived Rust files excludes those, leaving 13,735 declarations.
The working tree changed during measurement; exact bodies moved and fixture edits continued.
Two scans agreed on the following snapshot. The list of 86 replacement candidates was stable
across these moves. Rerun the script below if the printed test-source fingerprint differs.

| Match | Exact source | Only whitespace/comments | Same checks, other edits | Only added checks | Replaced or removed checks | Total |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Same path and name | 12,969 | 1 | 188 | 13 | 84 | 13,255 |
| Same name elsewhere | 457 | 0 | 7 | 0 | 2 | 466 |

That accounts for 13,721 same-name cases. The [14 unmatched names](../rust-focused-tests.md#archive-accountability)
are separate. Among the 294 changed beyond whitespace/comments, 195 retained the same
multiset of check expressions and 13 retained all and added more. Of the remaining 86,
56 had fewer expressions, 22 the same number and 8 more. A nested `matches!` counts
separately from the enclosing `assert!`; counts are not independent behaviors.

## Findings from the replacement candidates

- **Diagnostic gap at audit time:** `crates/dial-tools/src/tools/edit/hashline/tests.rs:527–544`
  (`empty_put_bodies_and_sections_name_the_corrected_operation`) used to check that an
  empty `PUT >2:` suggested removing the operation and did not suggest `CUT`. At the time
  of the scan **any** error passed. Other fixtures did not check that specific input.
  `hashline.rs:822–840,1087` deliberately drops empty insertions and empty sections and
  converts empty replacement bodies to cuts. The archived replacement/section refusals are
  therefore not equivalent either. The follow-up test checks the current empty-patch
  diagnostic without `CUT` advice and verifies a neighboring valid insertion survives.
  The previous suggestion to remove an operation is not part of the current diagnostic.
- **Different input sequence:** `tests/integration/agent/tool_catalog.rs:371` now explicitly
  loads `web_search` alongside `search_web`, then retries the alias. It still checks refusal
  in that batch, next-request availability, one approval and network denial. It no longer
  tests an unoffered alias *alone* causing a load followed by a canonical retry. The new
  refusal text is more specific. Do not count this as proof of the old implicit-load behavior.
- **Changed requirements, not helper extractions:** Desktop `identities/agent/tests.rs:80–201`
  now permits updates and deletion across chats and checks selection cleanup, consistent
  with the Unreleased changelog. Agent `workers/mailbox/tests.rs` now expects relay guidance;
  `workers/subagents/tests.rs` checks a default `moderate` rather than refusing omitted
  `solution_space`. Tools `fs/system/tests.rs` now accepts a positive process-page limit
  and rejects a negative one. The live image test in `tests/integration/cli_print/rpc_lifecycle.rs`
  checks that brief-answer guidance reaches the provider but stays out of user content and
  saved messages. These checks cannot establish parity with superseded expectations.
- **Helper extractions:** `agent/verify/checks/tests.rs:1269` still requires permission
  denial **and** no sentinel file in both automatic-check cases. `ui/overlay/models/tests.rs:188`
  requires `OverlayEvent::None` in place of inline checks. `ui/composer/tests.rs:475,4407`
  checks every row's display width and all three immediate message lanes, including empty
  non-selected lanes. `tests/integration/cli_print/rpc_lifecycle.rs:303` still checks
  `stopReason == "end_turn"` in both parked-session cases.
- **Tables and extensions:** The catalog tests retain host forms, both pricing paths,
  declared-kind tokens, API capabilities and image-provider cases. The rerank serialization
  check now compares a JSON value, not exact serialized bytes. The moved provider steering
  table checks announcement suppression and stored reasons across reuse. Git patch selection
  tries all 15 nonempty subsets of four changes in each direction, including the old singles
  and full set. Composer tests still check the newline sequence, blank drafts and history.

Review priorities remain changed inputs and shared helpers, including the 195 cases with
unchanged inline checks. Equality here ignores surrounding `cfg`, helper implementations,
fixture files, module registration, order of checks, execution frequency and implicit failures
such as `unwrap` or `?`. The scanner does not expand macros, evaluate conditional compilation,
handle nested block comments generally, or prove test discovery. No claim is made about
non-Rust tests, production equivalence, native behavior or runtime coverage.

## Reproduce the candidate list

Run from the repository root with Python 3. The script reads the ZIP without extracting it,
compares from `#[test]` through the balanced closing brace, and searches tracked and
non-ignored Rust sources for moves. Where names collide it requires one exact body match.
It prints each replacement candidate as archived path, name, active path and old/new counts.

```python
import hashlib, re, zipfile, subprocess
from collections import Counter, defaultdict
from pathlib import Path

lex = re.compile(r'''\s+|//[^\n]*|/\*.*?\*/|[bc]?r(\#*)".*?"\1|[bc]?"(?:[^"\\]|\\.)*"|b?'(?:[^'\\]|\\(?:u\{\w+\}|x\w\w|.))'|\w+|.''', re.S)
def tests(data):
    text = data.decode()
    tokens = [m for m in lex.finditer(text) if not m[0].isspace() and not m[0].startswith(('//','/*'))]
    w = [m[0] for m in tokens]
    stack, end, found = [], {}, {}
    for i, c in enumerate(w):
        if c in ('(', '[', '{'): stack.append(i)
        if c in (')', ']', '}'):
            j = stack.pop()
            assert '([{'[')]}'.index(c)] == w[j]
            end[j] = i
    assert not stack
    for i, c in enumerate(w):
        if c != 'test' or w[i-2:i+2] != ['#','[','test',']']: continue
        j = i + 2
        while w[j] == '#': j = end[j+1] + 1
        if w[j] == 'async': j += 1
        assert w[j] == 'fn' and w[j+1] not in found
        k = end[w.index('{', j)]
        checks = Counter(tuple(w[u:end[u+2]+1]) for u in range(j,k)
            if (w[u].startswith('assert') or w[u] in {'panic','unreachable','todo','matches','debug_assert','debug_assert_eq'})
            and w[u+1] == '!' and u+2 in end)
        found[w[j+1]] = text[tokens[i-2].start():tokens[k].end()], w[i-2:k+1], checks
    return found

old, live, moves = {}, {}, defaultdict(list)
with zipfile.ZipFile('archive/tests/original.zip') as z:
    for p in z.namelist():
        if not p.endswith('.rs'): continue
        a, b = z.read(p), Path(p).read_bytes() if Path(p).exists() else b''
        old[p] = tests(a)
        live[p] = old[p] if a == b else tests(b)
names = {n for p in old for n in old[p] if n not in live[p]}
for p in subprocess.check_output(['git','ls-files','-co','--exclude-standard','--','*.rs'], text=True).splitlines():
    if not Path(p).is_file(): continue
    if p not in live:
        b = Path(p).read_bytes()
        if not names.intersection(re.findall(r'fn\s+(\w+)', b.decode())): continue
        live[p] = tests(b)
    for n in names.intersection(live[p]): moves[n].append(p)
counts, sizes = Counter(), Counter()
for p in old:
    for n, (a,t,o) in old[p].items():
        options = [p] if n in live[p] else moves[n]
        if not options:
            counts['unmatched'] += 1
            continue
        if len(options) > 1: options = [q for q in options if live[q][n][0] == a]
        q, = options
        b,u,r = live[q][n]
        kind = ('exact' if a == b else 'style' if t == u else 'equal' if o == r
                else 'added' if not o-r else 'replaced')
        counts['same' if p == q else 'moved', kind] += 1
        if kind == 'replaced':
            x,y = sum(o.values()),sum(r.values())
            sizes['fewer' if x > y else 'more' if x < y else 'equal'] += 1
            print(p, n, q, x, y)
print(sum(counts.values()), counts, sizes)
# SHA-256 of scanned active test paths, names and source spans (not all repository files).
spans = sorted(f'{p}\0{n}\0{live[p][n][0]}\0' for p in live for n in live[p])
print(hashlib.sha256(''.join(spans).encode()).hexdigest())
# Snapshot: c5b4c197c333f4e6a06ced96f8b09c3ebcb31c592260c406bb36740fb5d083b5
```
