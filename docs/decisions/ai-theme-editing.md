# Decision record: AI theme editing (WP24)

Status: accepted for M3. Spec: §12.3, §16 (M3 e2e), §17 WP24, amendments A6, A9, A21.
Builds on `ai-helpers.md` (WP22 provider, quota, metering), `theme-builder-sandbox.md` (WP23
gates) and `ai-edit-prompts.md` (WP2 feasibility study).
Code: `crates/platform/src/ai.rs` (`Client::converse`), `crates/commerce/src/themes/ai_edit/`
(runs, tools, loop, fake agent, system prompt), `crates/commerce/src/themes/wish.rs` and `direct.rs` (wishes that need no edit), `crates/api/src/admin_themes.rs`
(`/admin/v1/themes/ai-runs*`, `/ai-wishes`, `/direct-changes*`, `/revisions/{id}/diff`), worker `themes.ai_edit`,
`apps/admin/src/pages/ThemeChat.tsx`, `apps/admin/src/components/ThemeAiEditor.tsx` (A/B tests),
`e2e/admin/theme-ai.spec.ts`, `e2e/admin/theme-chat.spec.ts`.

## 1. Shape

```text
admin ─POST /themes/ai-runs─► api (Admin, quota, one active run) ─job themes.ai_edit─► worker
worker: agent loop ── converse (Anthropic tool use | fake agent) ──► model
          │ tools on an in-memory copy of the base revision's source
          │ quick_check ─► builder: contract lint + types, answered in the same request
          │ run_checks ─► revision (change = 'ai', ai_run_id) ─► themes.build ─► builder (WP23)
          │               ◄── poll: fast_passed | failed + failures, pictures of the pages
          │ model stops ─► full check of that revision (Lighthouse) ◄── poll: ready | failed
          └─► ai_theme_runs: transcript, steps, counters, diff, report, summary, status
admin: progress + preview of the newest built version (poll), diff, check report ─► accept ─► normal preview / publish (A9) ─► rollback
```

- **The loop runs in the worker, outside the sandbox (A6).** The model only ever sees file
  contents and check reports; the sandbox only ever sees a source archive. No theme code runs
  outside the WP23 sandbox, and the model has no network, shell or database tool.
- **Provider:** the WP22 client got `converse` (Messages API with client tools, append-only
  history, the system prompt + tools cached with `cache_control`, top-level automatic caching of
  the growing history, `output_config.effort = high`, no forced `tool_choice` and no thinking
  parameter, both of which Opus 5.5 rejects when set). `refusal`, `max_tokens` and
  `schema_enforcement_failed` stops end the run (a cut `tool_use` input is never executed).
  Model: `AI_THEME_MODEL` (default `claude-opus-5-6`). Each turn may take minutes: a 10-minute per-attempt timeout.
- **Fake provider:** a scripted agent (`ai_edit/fake.rs`) answering raw API-shaped responses,
  so the same parser and loop run in tests, local stacks and e2e: read the home page → replace a
  line with itself plus a note quoting the request, write `checks/ai-edit.spec.ts` → `quick_check` →
  `run_checks` → summary. After a failed check it falls back to a plain note, once. A note that is already there ends as `unchanged`. The
  admin shows the "Demo AI" badge.

## 2. Tools and trust boundary

Everything the model sends is untrusted input.

| Tool | Rules |
|---|---|
| `list_files {prefix}` | editable files only, ≤ 1000 entries |
| (all file tools) | binary or oversized existing files are opaque: they cannot be read, replaced or deleted |
| `read_file {path}` | path rules below; UTF-8 text without NUL only (fonts/images refused), ≤ 256 kB |
| `write_file {path, content}` | path rules; ≤ 256 kB, no NUL; `theme.tokens.json` must pass the token schema (A6); no file/directory clashes; the whole source stays within A6 limits (50 MB, 5000 files) |
| `replace_in_file {path, old_text, new_text}` | `old_text` must occur exactly once (overlaps count), else an error with the number of matches; the result goes through `write_file`'s rules |
| `delete_file {path}` | path rules |
| `run_checks {page}` | refused unless the source changed and a `checks/*.spec.ts` was added or changed in this run; an unchanged source reuses the last result; otherwise starts with `quick_check` and stops at its problems without using a check run; then builds a revision and waits for the fast check (§3) |
| `quick_check {}` | contract lint and types of the current source; no revision, no check run used |
| `see_pages {pages}` | pictures of the last checked version for `home`, `category` or `product` |
| `page_data {methods}` | what the named SDK page methods return (below) |
| (checks) | neither check runs after an edit that failed in the same turn |

Path rules: the archive validator's syntax (`archive::path_problem`: no absolute paths, `..`,
`.`, empty segments, backslashes, odd characters, ≤ 240 chars) plus the scope
`src/**`, `public/**`, `theme.tokens.json`, `checks/<name>.spec.ts`. Platform files
(`package.json`, `astro.config.mjs`, `tsconfig.json`), `README.md` and anything else are out of
reach. Symlinks cannot exist: the workspace is a path → bytes map and the archive writer emits
regular files only; the builder re-validates the unpacked tree anyway (WP23).

The first message carries the request, the shop's locale and real paths, and the editable file list
(what `list_files` answers). `page_data` answers with the type each asked SDK page method returns (with
`null` where a 404 gives that) and the fields of all types these reach. The fields are rendered from the
page models' own schemas (`ai_edit/page_data.rs`); a test compares the methods with
`packages/storefront-sdk/src/server.ts`.

**Pictures.** The builder takes up to six (home, category and product page, phone 412 × 900 and computer
1280 × 860). The purchase test takes them last, also when it fails. A version that does not build has none.
The result of `run_checks` carries the two of the page the model named, whether it passed or failed, and
`see_pages` gives the others of the last checked version. The full check takes none and sends none. A
picture the model has is never sent twice: the answer says which it has already and lists only the ones that come
with it, in their order.

- `messages` and the stored transcript hold a storage key per picture. The client puts the bytes in when
  it builds a request (`with_pictures` in `platform::ai`), so every later request of the run carries the
  same copy again.
- A run reads each picture once and keeps it in memory. Opus 5.6 refuses its own thinking blocks when
  the messages before them changed, so a picture cannot come or go between two turns. One that cannot be read is
  replaced by a sentence that says so, and the run goes on.
- The keys are built from the shop and the revision the run just checked, and the names in the report
  only choose from the six known ones.
- A failed check with pictures is not sent as `is_error`: the API takes only text in an error result. Its
  text starts with "The check failed." instead. A failed check without pictures keeps `is_error`, and
  the step in the admin is failed either way.
- A picture costs `⌈width / 28⌉ × ⌈height / 28⌉` tokens: 495 for a phone, 1,426 for a computer, 1,921 for
  one page and 5,763 for all three. Opus 5.6 is in the high-resolution tier (2,576 px, 4,784 tokens), so nothing is scaled down.
  [Vision docs](https://platform.claude.com/docs/en/build-with-claude/vision), read 2026-12-24.
- They stay PNG. The first-party API takes 10 MB per picture in base64 and
  [128 MB per request](https://platform.claude.com/docs/en/api/overview#request-size-limits). The raw
  frames of 24 pictures would be 94 MB in base64, and PNG files are smaller than that. Six real ones were
  1.6 MB, so four checks are about 8 MB in base64. That also fits Amazon Bedrock (20 MB per request) and
  the other cloud platforms (30 to 32 MB), but nothing guarantees it there.
- Four checks can send up to 24 pictures, and three reference pictures make 27. Above 20, the API sets a stricter limit per picture, and the vision page
  says to keep both sides within 3,000 px. Ours have at most 1,568 px.
- The worker holds the PNG files of a run until it ends, and their base64 text twice more while a request
  is sent. The raw frames of 24 pictures are 71 MB, which bounds the files.
- At most, all pictures of all four checks in the first turn and all 25 turns used, pictures add 553k tokens to a run:
  $0.22 at the prices of Opus 5.6 when every later turn hits the prompt cache, $2.21 if nothing were cached.
  This is the documented formula, not a measured bill.

**Reference pictures.** A request can carry up to three pictures the merchant chose
(`POST /themes/ai-pictures`, then `pictures: [{id, name}]`).

- The upload has the types, the 20 MB limit and the decoder of media uploads (`media::encode`). It keeps
  pixels only and fits the longer side to 1,568 px, so one picture costs at most 3,136 tokens.
- They are no media assets: `theme-pictures/<tenant>/<id>` in the private bucket, no row, no public variant.
  The shop in the key comes from the session, so another shop's picture is refused
  like one that expired (`ai_picture_missing`).
- They go into the first message, after its text, with the same references, reader and token count as
  above. A follow-up gets only their names.
- `themes.maintenance` deletes them 7 days after the upload.

**Follow-ups.** A request can continue an earlier run (`continues_run_id`). It is a run of its own, with its
own limits, and one of the steps of a chain (`chain_id`).

- It starts from the source of the last version of that run that was built or checked, whether it passed or
  not. A run without one hands on the version it started from itself.
- The first message carries the requests, results and closing messages of the steps that lead to it (the
  newest 10, each text cut to 1,000 characters) and the last check report among them (6,000 characters).
  The old conversation is not replayed.
- Going back means continuing or accepting an earlier step. Nothing is deleted by it, and the agent does not
  hear of the steps left aside.
- `base_revision_id` is the version the chain began with. The diff and the parent of a version are measured
  from it, because accepting a step takes over all steps before it.
- "Nothing changed", `unchanged` and the rule about the functional check compare with the version the
  follow-up started from.

Unknown tools and malformed inputs (`deny_unknown_fields`) become `is_error` tool results the
model can react to. Every `tool_use` of a turn gets its result in one user message.

## 2a. Wishes that need no edit

`POST /themes/ai-wishes` (`themes/wish.rs`) asks a small model first (`theme_wish`, `claude-haiku-5-5`)
whether a wish is only a plain setting of the shop. The admin sends every wish there that has no picture,
starts from no insight and continues no edit.

| Wish | Done by |
|---|---|
| A named colour of the look ("green buy button", "brand colour #7a1f1f", "background …") | Look |
| A font from the list the look offers | Look |
| Corners: square, round, a size | Look |
| A text the merchant wrote, for a heading, text or button of the home page | Home page |
| Several of these at once | both |

Everything else is `needs_edit` and starts the full edit at once, as before: a wish that is unclear, mixed
with something else, asks for a better text without giving it, or is about one page only. So is an answer
that breaks a rule below, an answer that does not come within 30 seconds, and a value the live theme does
not use (`look_usage`) or a buy colour in a theme whose button text does not follow it.

- **The answer is checked, not trusted.** Colours, fonts and corners go through the check of the look form
  (`look::allowed`), a text through the check of its section. An unknown name, a value given twice, a language
  the shop does not have or a hidden section is refused. A text has to stand in the wish. The model only points
  at it, and what is published are the merchant's own letters and spaces from the wish (`as_written`).
- **Sorting writes nothing.** The admin shows every value before and after, with the live preview.
- **A change names the shop it was made for** (`made_for`: theme revision, saved look, live home page). A shop
  that changed since refuses it with `409 shop_changed`, also when only another part changed. The admin says so and
  offers to prepare the wish again.
- **The next wish is sorted against what waits.** The admin sends the waiting change along (`waiting`), and the
  answer is the whole new change. "White again" on a white shop takes a waiting green back (`as_today`).
  `no_change` means that what waits, or else the shop, looks like that already, and it leaves both alone.
- **All or nothing.** `POST /themes/direct-changes` (`direct::publish`) puts the look and the home page live in
  one transaction, with the checks, audit and A/B test locks of the two forms, and returns the versions it made.
  It writes the texts into a new version of the live home page. An unpublished home page is neither published nor
  touched; its editor says that the live page changed after it.
- **Take it back** (`POST /themes/direct-changes/undo`) names those versions. They have to be live still, in the
  same theme. Then the version before each of them goes live again, so earlier wishes stay.
- **The wish belongs to its shop.** When the merchant switches the shop or leaves the page while a wish is being
  sorted, no full edit starts.
- **Hard to read** colours are shown with the reason and cannot be published. The full edit is offered.
- The merchant can choose the full edit for the waiting wishes instead.
- The wish is not stored and not logged. The call counts towards the monthly allowance.

A follow-up of an AI edit that is not in the shop yet always goes to the full edit, also a simple one ("and a green
button"): the look and the home page belong to the live version, not to the one that waits.

## 2b. What a request costs

The same scripted work before and now: a scripted agent reads the same files, makes the same edits and writes
the same check on the shipped theme, with the real prompts and tools.

| Request | Before | Now | Now, calls put together |
|---|---|---|---|
| "Change the buy button to green" | 42,945 tokens, 5 calls, $0.079 | **1,776 tokens, 1 small call, $0.0002** | |
| "Change the headline to “…”" | 14,705 tokens, 2 calls, $0.042, and nothing changed: the agent only said where to do it | **1,780 tokens, 1 small call, $0.0002**, and it is done | |
| "Move the reviews above the description" | 57,158 tokens, 5 calls, $0.101 | 46,262 tokens, 5 calls and the small one, $0.071 | 27,575 tokens, 3 calls and the small one, $0.066 |
| A follow-up of it: "and a larger product name" | 70,481 tokens, 5 calls, $0.118 | 57,825 tokens, 5 calls, $0.088 | 32,561 tokens, 3 calls, $0.082 |
| For comparison: the green button as a full edit | 42,945 tokens, 5 calls, $0.079 | 42,304 tokens, 6 calls, $0.072 | 30,605 tokens, 4 calls, $0.069 |

- **Now** makes the calls one by one, as the old prompt asked. The last column puts the edits and the check into
  one turn, as the new prompt asks. The model decides, so the table has both.
- A colour shows on every page, so the full edit of it also looks at the other two pages with `see_pages`, as the
  prompt asks. One by one it then saves next to nothing.
- A wish that goes on to the full edit pays for the first look too: 1,758 tokens, $0.0002, which the third row holds.

Assumptions:

- **No real provider was called.** Thinking tokens, retries and failed checks are not in it, and the scripts fix
  the number of turns.
- About 4 characters per token of the request: prompt, tools or schema, and messages. Pictures by the documented formula.
- Dollars at the list prices of Opus 5.6 and Haiku 5.5. Every turn reads the input of the turn before from the
  cache and writes the rest to it.
- The small call really does the job in the test: its answer is published and taken back.

`theme_ai_tokens.rs` and `theme_wish_tokens.rs` in `crates/commerce/tests/it/` print the numbers of now. The
requests of before are recorded there (`BEFORE`), made at `e59d7189e`, the last `main` without this change:

```bash
here=$PWD; dir=$(mktemp -d)
git archive e59d7189e | tar -x -C "$dir"
cp crates/commerce/tests/it/theme_ai{,_tokens}.rs "$dir/crates/commerce/tests/it/"
echo 'mod theme_ai_tokens;' >> "$dir/crates/commerce/tests/it/main.rs"
cd "$dir" && THEME_TOOLS=before CARGO_TARGET_DIR="$here/target" scripts/with-test-db.sh \
  cargo nextest run -p commerce --locked --no-capture -E 'test(the_same_work_costs)'
```

What changed:

- The pictures of one page instead of three after a check.
- `page_data` on request instead of in every turn.
- `run_checks` starts with the quick check, so edits and check fit into one turn. The prompt asks for all
  reads in one turn and all edits with the check in the next.
- A file the model has and that did not change is not sent again.

**Cache.** Two breakpoints: after tools and system prompt, and at the end of the history. A test compares
the requests of a run: tools, system prompt, effort and all earlier messages stay the same byte for byte,
pictures included. Not measured: whether the provider reads the history from the cache on the turn that
brings the first picture.

## 3. Limits (all enforced server-side, per run)

| Limit | Value | End state |
|---|---|---|
| Model turns | 25 | `failed: turn_limit` |
| Check runs | 4 (the first + 3 repairs) | `failed: repair_limit` after the 4th failed check |
| Tokens | 3 M (input incl. cache reads/writes + output) | `failed: budget` |
| Cost | USD 8 at the configured list prices | `failed: budget` |
| Wall clock | 45 min, builds included | `failed: timeout` |
| Tenant monthly quota (WP22) | checked at start (402) and before every call | `failed: ai_quota_exceeded` |
| Concurrency | one queued/running run per tenant (unique partial index) | `409 ai_run_in_progress` |
| Output per turn | 32k tokens, shrunk so the call's worst case (estimated input at ~3 characters per token and the real cost of the pictures, uncached, plus the output allowance) fits the remaining token and cost budget | `failed: ai_truncated` |

An AI version is checked in three levels:

| Level | Runs | Started by | Costs a check run |
|---|---|---|---|
| quick | contract lint, types | the model (`quick_check`) | no |
| fast | build and every gate but Lighthouse | the model (`run_checks`) | yes |
| full | Lighthouse, on the artifact of the fast check | the platform, when the model stops | no |

`theme_revisions.check_stage` holds where a version is: `fast` → `fast_passed` → `full`. The version
stays `checking` until the full check passes. `ready` keeps meaning that every gate passed, so
accept, publish, base and A/B test refuse a half-checked version by its status. The builder callback refuses
`ready` for the first two stages, and so does a database constraint. NULL is every other version:
uploads, forks and colour changes keep one run of all their gates.

A failed full check goes back to the model with its reasons while check runs are left. After a passed
one with a speed note the model hears the note once; if what it does then does not pass, the version
that passed stands.

A run that ends, or whose worker died, fails its versions that are still on the way, so none holds a
build slot; the builder's later callbacks for them are refused. A version waiting in `fast_passed`
holds no slot. `themes.maintenance` leaves it alone while its run works and fails it after 30 minutes
otherwise.

The budget is also checked after every response, before its tools run (a response that
overshoots ends the run, even a final answer). Cancellation (`POST …/cancel`) stops a queued
run at once and a running one within seconds: it is polled while the model answers (the call
is abandoned) and while a build runs, and the final status write turns a success into
`cancelled` if the cancellation raced the end. The deadline bounds model calls the same way.
Each response is saved before its tools run, and each check's report and diff snapshot are
saved when the check finishes, so a crash keeps the evidence. A job retry of a run that already started marks it
`interrupted` instead of resuming (never spends twice); the hourly `themes.maintenance` fails
runs `running` but silent for 60 minutes (a dead worker would otherwise block the tenant's
next run).

When the model stops with changes it never checked, a fast check runs if a check run is
left; otherwise the run fails as `unverified`. A run succeeds only if the full check of its
**final** source passed.

`unchanged` is a result, not a failure: the model stopped by itself with a reason, the source equals
the base, no edit was refused and no check ran. Such a run has nothing to accept or
discard. A run that stops without a change in any other way is `failed: no_changes`.

A page over the LCP target (1.5 s) but within the limit (2 s) does not fail for it. The builder marks it with
`missed_lcp_target_ms` in the report of the full check; the model hears it once and the panel names the page.

The model never fills in facts about the shop (sizes, delivery times, cards, guarantees, addresses):
it leaves them out and asks for them in its closing message (a rule in `system.md`).

## 4. Review, accept, publish

A run keeps: the transcript (the API history, append-only, thinking blocks included), the
steps (tool, path, ok, short detail) the admin shows as progress, the diff from the base
revision's source (unified, `similar`, ≤ 1 MB), the last check report, the model's summary,
counters and usage (`ai_usage.feature = 'theme_edit'`).

**The conversation** (`/themes/edit`, `pages/ThemeChat.tsx`). The merchant writes on the left and sees the
shop on the right; on a phone these are two tabs. One conversation is a chain of runs plus the wishes done
without one (§2a), in the order they were said.

- The next wish continues the run the preview shows. After a change went to the shop, or in a new
  conversation, a wish starts from the live version and can be done without an edit. It is then a chain of its
  own, without the insight of the one before; what was said before stays above it.
- Opening an earlier conversation, or a new one, leaves a waiting simple change behind, like a page that is closed.
- One thing at a time: while a wish is sent, published, taken back or handed to AI, the other buttons wait.
- While AI works, four steps say what happens (`runPhase`). Steps, code, tokens and reasons are one click away.
- The preview shows the newest built version while its checks still run, and keeps the last one when the run
  fails or is stopped. Without one it shows the version the run started from, else today's shop. It never
  mixes two builds: the button to publish needs the version on screen to be the final one.
- **The page stays.** Every version has its own preview host, so the admin cannot read the address of the
  frame. The preview script tells it the path with its `look-preview-ready` message, and the next build, and
  today's shop in "before and after", open the same path. The admin takes a path only (`isPagePath`).
  The frame stays loaded behind the other tab of a phone.
- "Today's shop" never shows an unpublished home page: its link is made for the live one (`live` of
  `POST /home/preview`).
- **One step to the shop.** "Put it in the shop" asks once, then calls accept and publish. Both keep their
  checks. When publishing is refused, the run stays accepted and the button only publishes.
- "Take it back" publishes the version before. An earlier wish can be shown again and continued. A discarded
  one leaves the conversation at the wish before it.
- A problem is one sentence and one next step (`problemOf`): try again, let AI repair it, edit the wish, or
  see the allowance. It belongs to the wish it stands under, whichever version is shown. Trying again sends the
  reference pictures too; one that expired is asked for again.
- A page over the speed target is named under every version that was measured, also one that failed another
  check. A version with such a page is not called fast.
- The closing message of the agent is a list of what changed, one line each.

Every `run_checks` is a normal revision (`change = 'ai'`, `ai_run_id`, the prompt) so the
gates, previews and screenshots of WP23 apply unchanged. **An AI revision that was never
published can be published, or used as the base of another AI run, only if it is the final
revision of an accepted run** (`409 ai_run_not_accepted`). Accepting needs Admin
and the revision still `ready`; publishing still needs Admin + a fresh login (A9) and moves the
pointer atomically with an edge purge; rollback is the WP23 one. Discarded runs keep their
revisions unpublishable.

A follow-up starts from a version nobody accepted, and that is the only way to do so. The client names the
run and the server takes the version from it, so the gate itself has no exception. Accepting a step frees
only the final version of that step.

When the live theme changed since the chain began, accept and publish work as for a single run: publishing
replaces the whole theme, and nothing is merged.

**A/B tests.** A run can build the new version of a test (`test_goal`, kept by its follow-ups). The goal goes
into the first message as one more field with one more instruction; a run without a goal gets the message it
always got. `POST /experiments` with a change of kind `ai_run` accepts the run and prepares the test in one
transaction, and holds the run's row meanwhile, so a discard at the same moment ends in `409
invalid_transition` and no test. A test of an AI version that was never published and not accepted is
refused with `409 ai_run_not_accepted` when it is prepared and when it is started. A test that already runs is
not touched.

## 5. Threat model additions

| Threat | Control |
|---|---|
| Prompt injection via the merchant's prompt, theme files or check output ("read ../../.env", "write package.json") | The model's capabilities are the seven tools; the server validates every call (§2). Injected text can at most produce a theme change inside the contract, which the gates check and the staff reviews (diff + report) before accepting. |
| Text in a picture gives the model instructions (a product name, a review) | The system prompt says that a picture is output of the theme and holds none. The rest is the row above: the same tools, the same validation. |
| Text in a reference picture gives the model instructions, or the picture shows another shop's brand | The system prompt says that text in it is no instruction and that logos, texts and photos are not taken from it. The rest is the first row, and the staff's review. |
| A reference picture carries metadata or belongs to another shop | Re-encoded to pixels at upload; the key is built from the shop of the session. |
| Model writes hostile theme code (exfiltration, crypto-mining, XSS) | Same as a hostile upload (WP23 threat model): lint, sandboxed build without network, browser checks on an internal network, CSP at the edge, restricted binding (A7). Functional checks written by the model run as untrusted code in the sandbox (exit code only). |
| Model forges a passing check | The gate result comes from the builder, not from the model; a check the model writes can only make its own change fail. |
| Budget abuse (a tenant or an injected prompt burning tokens) | Per-run limits (§3), monthly quota, one active run per tenant, Admin role. |
| A wish or the shop's texts steer the small model | Its answer can only name values of the two forms (§2a), and staff confirm each. |
| Cross-tenant | `ai_theme_runs` has RLS + FORCE (tests); revisions are created in the run's tenant transaction; the worker reads the run under its tenant. |
| Unreviewed AI code going live | Publish gate (§4) + audit (`theme.ai_run_started/accepted/discarded/cancelled`, `theme.published`). |

Residual risks: an injected instruction producing a plausible, contract-conforming but
unwanted change (the review is the control); the model's quality (the WP2 study found 8/10
prompts pass within 3 repairs with full repository knowledge; a 25-turn loop with only the
contract will do worse on cross-cutting requests).

## 6. Data portability and GDPR (WP13b)

`ai_theme_runs` is included in the tenant export (every RLS-forced table, WP13b) with all
columns: prompts, transcripts, diffs and reports are the merchant's own data and hold no
secrets (the API key is a request header, never stored). Customer erasure does not touch it:
runs are written by staff about theme code and carry no shopper data (like `ai_proposals`);
`created_by` is a staff user id.

The names of reference pictures are in the export with their run. The files are not: they are working
material that is gone after 7 days, and often a picture of somebody else's shop.

## 7. Deviations and follow-ups

- Tool scope includes `checks/<name>.spec.ts` (the WP23 functional-check hook the spec asks the
  agent to write); the spec's list names `theme.config.ts`, which A6 replaced with
  `theme.tokens.json`.
- "3 check-repair cycles" is read as 4 builds (the first check + 3 repairs).
- Budgets are constants, not configuration (no requirement to tune them per tenant yet).
- Runs are claimed from their own queue (`themes-ai`) by 2 dedicated loops per worker
  process, so a run waiting for its build never holds a slot of the default queue the build
  job needs. More concurrent runs than loops wait `queued` (cancellable at once).
- AI check revisions count towards the WP23 GC of "ready beyond the newest 5". The versions of a chain are
  spared while its newest step is younger than 7 days, so that the staff can go back to them, but none
  longer than 30 days. Sources are never deleted, so an older step can still be continued.
- The `client-visible` lint flags every `client:visible` in `.astro` files (over-approximation
  of "an island whose server render can be empty").
