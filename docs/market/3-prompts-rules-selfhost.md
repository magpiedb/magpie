# Part 3: prompt tools, company rules, self-hosting and limits (ANU-55)

Read on 2026-11-29. Public pages only. No product was run. No login, no trial.

How to read this file:
- Each cell has a verdict (yes / no / partly / not found), the key facts, and source tags such as `LF3`.
  The tags are in section 6 with their links.
- Short phrases in "quotes" are the words of the source page.
- "not found" means: the pages we read do not say it. It does not mean the product cannot do it.
- "docs unclear" means: two pages disagree. Both tags are given.
- How the facts were read: page-reader helpers read the pages and gave quotes. Then I checked the raw page text
  myself for the numbers that matter most (section 8 says which). Facts that I did not re-check are still from a
  named page, but through one reader only.

Product names in the tables: LF = Langfuse, LS = LangSmith, BT = Braintrust, DD = Datadog LLM Observability
(the docs now also call it "Agent Observability"), PX = Arize Phoenix, OP = Opik (Comet), HE = Helicone,
LM = Laminar, WV = Weave (Weights & Biases; its docs and price page now live on coreweave.com), ML = MLflow
(open source; "Databricks only" is marked where a fact is about the Databricks service).

---

## 1. Area A: prompt tools

These are mostly not a database job. The database part is the link: a span must be able to carry a prompt name
and version, and the store must filter and group by it.

| Feature | Langfuse | LangSmith | Braintrust | Datadog LLM Observability | Arize Phoenix | Opik (Comet) | Helicone | Laminar | Weave (W&B) | MLflow |
|---|---|---|---|---|---|---|---|---|---|---|
| Prompt versions and labels | yes. Versions and labels (for example "production"). LF24 | yes. Each save is a commit; commit tags; "staging" and "production" are reserved. LS1 LS2 | yes. Versions; environments ("production", "staging", "dev") on Pro and Enterprise; no labels found. BT1 BT2 | partly. Versions (a hash of the template if none is given); a "Deployment" field per version; no labels found. DD1 DD2 | yes. Versions and tags; default tags "production", "staging", "development". PX1 PX2 | partly. Numbered versions that do not change; environments; no labels found. OP1 | partly. Versions; environments "development", "staging", "production"; labels not found. HE1 HE2 | no. No prompt store. "Agent versioning is in beta": versions come from the system prompt and tools. LM1 LM21 | yes. "versioned objects", aliases and tags. WV1 | yes. Versions that do not change, aliases (for example `production`), tags. ML1 |
| Link from a trace to a prompt version | yes. The prompt object is passed to the generation; rows carry promptId, promptName, promptVersion. "Only generation observations are linked." LF1 LF14 | not found (pages read: LS1, LS2) | yes. "the prompt's ID and version in the LLM span's `metadata.prompt`". BT3 | yes. A `prompt` object on the LLM span (name, version, template, variables); OTel attribute `_dd.ml_obs.prompt_tracking`. DD1 | partly. Span attribute `llm.prompt_template.version`, a free string. No stated link to the stored version. PX3 | yes. `get_prompt` inside a tracked function: "lets Opik link the prompt version to the trace automatically". Field name not given. OP2 | yes. `prompt_id` with `version_id` or `environment` in the request body; header `Helicone-Prompt-Id`. HE2 HE3 | partly. A release or inferred version on every span (`lmnr.span.release`, column `agent_versions`). Not a prompt object. LM1 | partly. By reference (`weave.ref("name:v3")`). No trace field is documented. WV1 | yes. `load_prompt()` inside a traced function "creates an automatic link to the trace"; search filter `prompt = "name/version"`. ML2 ML11 |
| Playground | yes. LF2 | yes. LS1 | yes. BT4 | yes. DD3 | yes. PX24 | yes. OP3 | yes. HE1 HE5 | yes. LM2 | yes. WV2 | yes, but it needs "an AI Gateway chat endpoint". ML3 |
| Replay a trace's model call with changes | yes. "Add to → Playground"; tool observations only "in the OpenAI ChatML format". LF2 | not found (pages read: LS1, LS2) | yes. "Run" on a prompt span opens "Run prompt"; from logs: "Iterate in playground". BT5 BT8 | yes. "Reproduce a run by populating ... Playground with the exact template and variables from any span." DD1 | yes. "Span Replay": "load any LLM span ... into the Prompt Playground and replay it". PX4 | not found. The agent playground runs your own local agent again, not a saved call. OP3 | not found in the UI docs. Replay only by script. HE4 | yes. "Experiment in playground" on any LLM span; the debugger can "Rerun against the recorded trace". LM2 LM3 | yes. "Open chat in Playground" on a call; edit and retry. WV2 | not found. The playground is not linked from traces. ML3 |

Counts for area A (they match the cells above):
- Prompt versions: yes 6 of 10 (LF, LS, BT, PX, WV, ML); partly 3 (DD, OP, HE); no 1 (LM).
- Link from trace to prompt version: yes 6 of 10 (LF, BT, DD, OP, HE, ML); partly 3 (PX, LM, WV); not found 1 (LS).
- Playground: yes 10 of 10.
- Replay of a trace's model call: yes 6 of 10 (LF, BT, DD, PX, LM, WV); not found 4 (LS, OP, HE, ML).

---

## 2. Area B: rules that companies need

| Feature | Langfuse | LangSmith | Braintrust | Datadog LLM Observability | Arize Phoenix | Opik (Comet) | Helicone | Laminar | Weave (W&B) | MLflow |
|---|---|---|---|---|---|---|---|---|---|---|
| Retention setting | yes. Per project, in days, "minimum of 3 days". Cloud: Pro and Enterprise only. Default: no deletion. A separate "data access" window by plan (30 days / 90 days / 3 years) hides old data and does not delete it. LF3 LF22 | yes. Two tiers per trace: base "14 days", extended "180 days" (cloud). Enterprise picks "30, 60, 90, 120, 150, or 180 days" per workspace. Self-hosted and BYOC: 14 and 400 days. LS3 LS4 | yes. By plan: "14-day retention" (Starter), "30-day retention" (Pro, up to 180 days at "$0.50/GB/mo"), Enterprise custom up to 365 days. Enterprise rules per project and per object type; "the shortest retention period wins". BT6 BT7 | yes. "15 days ... on all plans by default"; add-on for "30, 60, or 90 days", through the account team, not in the UI. DD4 | yes. Per project policy "time based or trace count based". Default 0 = "Infinite retention". PX5 | partly. By plan, no setting found: "60-day data retention" (Free, Pro); add-on "from 60 days to 400 days"; Enterprise custom. Free plan: a workspace not opened for 90 days is deleted. Self-hosted: no retention setting found (only a move to cold storage). OP4 OP21 | partly. By plan: "7 days" / "1 month" / "3 months" / "Forever"; Enterprise also "Configurable retention". No setting documented. HE5 | partly. By plan "data access": 7 days / 3 months / 1 year / custom. No setting documented. LM4 | not found. The TTL page asks for an access code. The price page has a row "Customizable data retention" with no values we could read. WV3 WV15 | partly. No delete timer. "Trace archival" moves old span payloads out of the SQL store by a retention value (server, workspace or experiment, for example "14d"). ML4 |
| What retention deletes | Traces, observations, scores, media. Not audit logs, not dataset items. Cloud job "roughly once an hour"; self-hosted once a day. LF3 | "All user data associated with the trace, such as inputs and outputs"; some metadata "may be retained indefinitely". New traces only. LS4 | Logs older than the period; a whole experiment; dataset rows. Audit logs are kept. BT6 | "everything stored on the span", with cost, tokens and evaluation scores. DD4 | Traces outside the window; empty sessions. Each policy has "a CRON schedule" ("weekly by default"). PX5 | not found | not found | not found | not found | Span payloads move to an archive; "does not currently support restoring archived span payloads". ML4 |
| Delete one trace | yes. UI and `DELETE /api/public/traces/{traceId}`; batch of ids, "up to 1,000 trace IDs". LF4 LF15 | yes, API only: `POST /api/v1/runs/delete`, "up to 1000 traces per request". UI: not found. LS4 | yes. UI ("Delete selected rows"); API: send the row again with `_object_delete: true`, by row id. BT8 BT10 | no. Self-serve delete is for Logs only; for other products "contact Support". DD6 | yes. REST "Delete a trace by identifier" ("permanently"); also a span and a session. PX21 PX22 | yes. REST "Delete trace by id" and "Delete traces"; permission "Delete traces, spans, and threads". OP19 OP5 | not found. The REST index has no delete call for requests. HE7 | not found. The audit log records "Deleting traces"; no method is documented. LM5 | yes. UI, `Call.delete`, `delete_calls`, `/calls/delete`. "Deleting a call will also delete all of its children." WV4 WV20 | yes. `delete_traces(trace_ids=[...])`; a UI section. "Deleting a trace cannot be undone." ML5 |
| Delete by user id | partly. The docs name the case ("deleting a user's traces by `userId`") but give no call for it: list the ids, then batch delete. LF4 | partly. By metadata: "match any of the specified metadata key-value pairs", across a workspace. No user id call. LS4 | partly. Find rows with SQL (example `metadata.user_id = 'test-user'`), then delete by id. BT8 | no. DD6 | not found | not found | not found. A user query call exists, read only. HE7 | not found | not found | not found |
| Delete by filter, or a whole project | UI: all rows that match a filter. API: ids only. Project: yes (UI and API). LF4 LF8 | Filter: metadata only. Project: not found. LS4 | Filter: API only (SQL, then ids). Project: yes (UI, CLI, API). BT8 BT9 | no. DD6 | By time only: "Traces older than the given date will be purged". Project: yes (UI, REST). PX5 PX6 | Filter: not found. Project: yes (REST "Delete project by id"); workspace delete in the admin screen. OP19 OP6 | not found | not found | Filter: not found. Project: not found for Weave. WV4 | By time: `max_timestamp_millis`. Filter: not found. ML5 |
| Documented delete time | yes. "within 15 minutes of the delete call"; a very large project "can take multiple days"; "no deletion confirmation". LF4 | yes. "not instant"; "Most deletes are hardened within 6 hours or sooner." LS4 | not found | not found for LLM spans | not found. Disk space comes back later (Postgres "vacuuming"). PX5 | not found | not found | not found | not found | not found |
| Masking in the SDK (before data leaves the app) | yes. A mask function (`mask_otel_spans`, `mask`); you write the rules. LF5 | yes. `create_anonymizer` (your regex); a secrets preset; `process_inputs` / `process_outputs`. LS5 LS6 | yes. Masking functions for input, output, metadata and more. BT11 | yes. Span processors can change input and output or drop a span. DD8 | yes. OpenInference settings and environment variables. PX7 | yes. `opik.hooks.add_anonymizer(...)`; your regex or function. OP7 | partly. Only whole-body switches (see "do not store"). HE6 | partly. Only per-function switches `ignore_input` / `ignore_output`. LM7 | yes, Python only. `redact_pii` with Microsoft Presidio; entity list (email, phone, person, credit card, US SSN and more). WV6 | yes. Span processors, "applied at client side". ML6 |
| Masking at ingest (server side) | partly. Self-hosted Enterprise key: "server-side data masking". Cloud: "Langfuse stores the data as-is." LF18 LF25 | not found. (Read-time hiding by ABAC rights `runs:read-inputs`, `runs:read-outputs`.) LS7 | yes, "in private preview". Categories: names, emails, phone numbers, locations, government IDs, financial, credentials and more. BT11 | yes. "Sensitive Data Scanner can scan Agent Observability traces, including inputs and outputs"; redact, partly redact, hash. DD7 | not found | partly. "Opik stores traces exactly as they are logged"; masking on read by role, Enterprise, preview. OP8 | not found | yes. A PII model runs "before storage"; modes Off / On / Dual; per project; "Pro and Enterprise plans on Laminar Cloud". LM6 | yes. Org setting "Redact PII in Weave traces": email, phone, US SSN, payment card; "applies to new writes only". WV7 | not found |
| "Do not store inputs" mode | not found | yes. `LANGSMITH_HIDE_INPUTS`, `LANGSMITH_HIDE_OUTPUTS`, `LANGSMITH_HIDE_METADATA`. LS5 | not found | not found | yes. `OPENINFERENCE_HIDE_INPUTS`, `OPENINFERENCE_HIDE_OUTPUTS` and more. PX7 | not found | yes. Headers `Helicone-Omit-Request` / `Helicone-Omit-Response`: "does not store the request or response but it still sends it to our backend". HE6 | partly. Per function (`ignore_input`); with PII mode On "the original text is never persisted". LM6 LM7 | not found | not found |
| Roles (RBAC) | yes. "Owner", "Admin", "Member", "Viewer", "None". Project-level roles: Teams add-on or Enterprise. LF6 | yes. Organization roles and workspace roles (Admin, Editor, Viewer); custom roles and ABAC on Enterprise. LS9 LS7 | yes. Groups "Owners", "Engineers", "Viewers"; custom groups and object rights on Enterprise. BT12 | yes. Permissions `llm_observability_read` / `llm_observability_write`; restricted data sets by tag. DD9 DD10 DD11 | yes. "admin", "member", "viewer". PX8 | yes. Organization: "Admin", "Member", "View-Only Member". Workspace: "Manage", "Write", "Annotate", "Read". docs unclear on plan: the price page lists RBAC under Enterprise. Self-hosted: "without user management features". OP5 OP4 OP13 | not found | yes. "owner, admin, or member"; "Trace-level RBAC" on Scale. LM5 LM4 | yes. Organization and team roles; "Custom Roles (Enterprise-only feature)". WV8 | yes. "READ", "USE", "EDIT", "MANAGE", "NO_PERMISSIONS" with the basic-auth app. ML7 ML8 |
| SSO | yes. "via OIDC only. SAML is not supported." Pro with Teams add-on, Enterprise, self-hosted. LF7 | yes. SAML 2.0 on Enterprise. LS9 LS10 | yes. SAML/OIDC "only available on the Enterprise plan". BT13 | yes. SAML (Datadog-wide). DD25 | yes. OAuth2/OIDC and LDAP. SAML only in Arize AX. PX6 PX8 | yes. "Enterprise SSO (OAuth 2.0, SAML, and LDAP protocols)". OP4 OP9 | yes. "SAML SSO" on Enterprise. HE5 | partly. OAuth login (GitHub, Google, Azure AD, Okta, Keycloak) when self-hosted; plan for SSO not found. LM9 | yes. "SSO is available for all Enterprise licenses". WV8 | partly. Not built in: "a custom plugin or using a reverse proxy". ML9 |
| API key scopes | yes. Project keys with presets, one is "Viewer" (read only); organization keys. LF6 | yes. Personal tokens, service keys (one workspace, several, or the organization), tracing keys that "do not grant access to stored traces". LS8 | partly. User keys and service tokens. Read-only: not found. docs unclear on project scope. BT13 BT16 | partly. API key plus application key; scopes exist, list not read. DD24 | partly. System keys and user keys; rights follow the role. PX9 | not found | partly. "all keys have write access". HE3 | partly. Project API keys, "scoped to a project". LM8 | partly. Personal keys, service accounts, organization keys. WV9 | not found |
| Audit log | yes. Enterprise only. LF9 | yes. Enterprise. LS11 | yes. Enterprise only. BT15 | yes. Audit Trail (Datadog-wide). DD12 | not found | not found | not found | yes. Scale and Enterprise on cloud; "on every workspace" when self-hosted. LM5 | yes. "Available for Enterprise plans only" (platform). WV10 | not found |
| Compliance statements | SOC 2 Type II, ISO 27001, HIPAA with BAA ("Pro plan or higher"), GDPR with DPA. LF10 | SOC 2 Type II, ISO/IEC 27001:2022, "HIPAA compliant", GDPR; DPA on request. LS12 LS13 | SOC 2 Type II; BAA (Enterprise); DPA. ISO 27001: not found. BT16 BT7 | Trust center lists SOC 2 Type 1 and Type 2, ISO/IEC 27001, GDPR, HIPAA. LLM Observability is on the HIPAA list; BAA. DD14 DD13 | Arize trust center (whole company): SOC 2, ISO/IEC 27001, GDPR, HIPAA, PCI DSS. The Phoenix docs send you to Arize AX "When SaaS compliance ... are a requirement". PX10 PX11 | Enterprise: "SOC 2, ISO 27001, ISO 9001, HIPAA, and GDPR compliance". OP4 OP10 | "SOC-2 Type II"; Team plan: "SOC-2 & HIPAA compliance"; GDPR through regions. ISO: not found. HE5 HE8 | Scale: "SOC 2 Type II & HIPAA"; "DPA" in the list. GDPR text: not found. LM4 | ISO/IEC 27001, 27017, 27018; "compliant with SOC 2 Type 2 and HIPAA"; GDPR "alignment". WV11 | none for open source. "Your trace data is hosted on your own infrastructure." ML14 |
| Data region choice | yes. US (Oregon), EU (Ireland), Japan (Tokyo), HIPAA (US). To change: a new account. LF11 | yes. GCP US, GCP EU, GCP APAC, AWS US, Azure US. LS14 | yes. US and EU; "cannot" change later. BT18 | yes. Sites US1, US3, US5, EU1, AP1, AP2, UK1 (and two gov sites where the product is "not supported"). DD15 | not found | partly. "Data Region": US (Free, Pro), Custom (Enterprise). OP4 | yes. "Choose between EU and US regions". HE8 | not found. "On-premise" on Enterprise. LM4 | not found | not applicable (self-host) |
| Export from the UI | yes. "CSV" and "JSON". LF13 | not found | yes. "Download as CSV" or "Download as JSON". BT8 | not found | not found. (CLI `px trace list` saves "each trace as a JSON file".) PX13 | yes. "Export CSV", "up to 100 traces or spans at a time"; the price page says CSV or JSON. OP11 OP4 | not found in the docs. (The price page has a row "Data export".) HE5 | not found for traces. (SQL results to a data set; audit log to CSV.) LM10 LM5 | yes. Export window, "multiple formats" (names not given). WV5 | not found |
| Scheduled export to S3 or a warehouse | yes. S3, GCS, Azure; "every 20 minutes, hourly, daily, or weekly"; "Parquet (default), CSV, JSON, or JSONL". Teams add-on, Enterprise, self-hosted. LF12 | yes. "S3-compatible bucket in Parquet format"; "interval_hours must be between 1 and 168". Enterprise for new accounts since 2026-08-03. LS15 | yes. S3 or GCS; "JSON Lines" or "Parquet"; "5 min to 1 day". Enterprise only. BT19 | not found | not found | not found | not found. "We currently provide: CLI tool ... REST API". HE9 | not found | not found | not found in open source. (Databricks only: traces in Delta tables. ML20) |
| Read API and its rate limits | yes. Observations API v2. General API: "30 req/min" / "100 req/min" / "1,000 req/min" (Hobby / Core / Pro and Enterprise). LF14 LF15 | yes. `POST /api/v2/runs/query`: "300 requests" per "10 seconds" per key. LS16 LS3 | yes. REST and SQL (`/btql`). SQL timeout "30 seconds". A KB page: "20 requests per minute". BT19 BT7 BT20 | yes. Export API (search and list spans); page limit at most 5000; "50 MB size limit". Rate limit: not found. DD16 | yes. REST and Python client (dataframes). Limits: not found. PX12 PX22 | yes. REST and SDK search. docs unclear: FAQ says "`2,000` request/minute per user" and 30 per minute for search; the price page says API rate limits "Unlimited". OP11 OP12 OP4 | yes. REST query and SQL (HQL). "10 calls/min", "60 calls/min", "1,000 calls/min" by plan; HQL "300,000 rows maximum per query", "30 seconds". HE11 HE10 HE5 | yes. `POST /v1/sql/query`, "Only `SELECT` queries". A 429 exists; no numbers. LM10 | yes. `client.get_calls`, `/calls/stream_query`. Limits: not found. WV5 WV12 | partly. `search_traces` (pandas). REST read calls: not found on the pages read. Limits: none in open source. ML11 |
| Tenancy model | organization → project → environment. The project is the data wall ("Every record is associated with a `projectId`"). Environments are labels. LF6 LF25 LF16 | organization → workspace → project (now called "agent") → environments; resource tags. The workspace "separates trust boundaries". LS8 | organization → project → object. Region is fixed per organization. BT18 BT12 | site → organization (and child organizations) → `ml_app` → `env` tag. Sites share nothing. DD15 DD8 | one instance → projects. Nothing above a project (that is in Arize AX). PX14 | organization → workspace → project. A workspace has "isolated data". OP6 | organization only (1 / 1 / 5 / unlimited by plan). Project level: not found. HE5 | workspace → project. No environment level. LM8 | organization → team (entity) → project. WV8 | workspace (opt-in) → experiment → run and trace. "logical separation"; for strict walls "run independent MLflow deployments". ML10 |

Counts for area B (they match the cells above):
- A retention setting that the customer controls: yes 5 of 10 (LF, LS, BT, DD, PX); partly 4 (OP, HE, LM, ML); not found 1 (WV).
- Delete one trace: yes 7 of 10 (LF, LS, BT, PX, OP, WV, ML); no 1 (DD); not found 2 (HE, LM).
- Delete by user id as one documented call: 0 of 10. Partly 3 (LF, LS, BT); no 1 (DD); not found 6.
- A documented delete time: 2 of 10 (LF "within 15 minutes", LS "within 6 hours"). No product documents a proof that the data is gone.
- Masking in the SDK: yes 8 of 10; partly 2 (HE, LM).
- Masking at ingest: yes 4 of 10 (BT in preview, DD, LM, WV); partly 2 (LF, OP); not found 4 (LS, PX, HE, ML).
- A "do not store inputs" switch: yes 3 of 10 (LS, PX, HE); partly 1 (LM); not found 6.
- Roles: yes 9 of 10; not found 1 (HE).
- SSO: yes 8 of 10; partly 2 (LM, ML).
- Audit log: yes 6 of 10 (LF, LS, BT, DD, LM, WV); not found 4 (PX, OP, HE, ML). Where a plan is named it is the top plan: Enterprise for LF, LS, BT, WV; Scale and Enterprise for LM.
- SOC 2 and HIPAA statements: 9 of 10 (all but open-source MLflow). For Phoenix the statement is for the company, not for Phoenix.
- Data region choice: yes 5 of 10 (LF, LS, BT, DD, HE); partly 1 (OP); not found 3 (PX, LM, WV); not applicable 1 (ML).
- Export from the UI: yes 4 of 10 (LF, BT, OP, WV); not found 6.
- Scheduled export to a bucket: yes 3 of 10 (LF, LS, BT), each on a paid top plan; not found 7.
- A read API: yes 9 of 10; partly 1 (ML). Rate limit numbers: 5 of 10 (LF, LS, BT, OP, HE).

### What the store must be able to do (area B)

One line per feature. These are needs that follow from the table, not things Magpie has today.

- **Retention:** delete all data of a tenant that is older than N days, per tenant or project, on a timer; delete
  spans, summaries, scores and session rows together; say in the docs how late the delete can be. A second, longer
  period for chosen traces (LangSmith "extended", Datadog annotated traces) is a common ask.
- **Retention by size or count:** also allow "keep the newest N traces" (Phoenix) for local and small installs.
- **Delete one trace:** delete a trace with all its spans and scores by trace id, and many ids in one call
  (Langfuse and LangSmith allow 1,000 ids per call).
- **Delete by user id:** delete all data of one user id (and of one session id) in one call, within a stated time,
  and prove that it is gone from the files, not only hidden. No product of the 10 documents this proof.
- **Delete by filter and by project:** delete by time range and by an attribute filter; drop a whole tenant fast
  (one folder per tenant makes this a folder delete).
- **Private data:** let the caller mask before the write (a hook in the library and in the server), and keep
  "no input, no output" spans useful: counts, tokens, cost and time must still work when the text fields are empty.
- **Masking at ingest:** a place in the server write path where a rule set or a model can change text before it is
  stored and indexed; new writes only is the norm. If the text was indexed before the rule existed, the old index
  entries must be removable too.
- **Access:** the store needs a hard wall per tenant, and inside a tenant a project field on every row; keys with
  rights (read, write, write-only for ingest) and a place for a role check; a log of who read and who deleted.
- **Compliance:** these are company papers, not engine work. The engine part: encryption at rest, data in a chosen
  region (the files live where the user puts them), delete with proof, and an audit log.
- **Export:** stream all rows of a filter as JSON lines or CSV; write a time range to a bucket as Parquet on a
  timer (every 5 minutes to 1 week in the three products that have it); a read API with paging that stays correct
  under load; rate limits per key.
- **Tenancy:** three levels are the norm (organization → project → environment). The store needs: tenant (hard
  wall), project (a field with a filter on every query), environment (a tag).

---

## 3. Area C: running it yourself, prices and limits

| Feature | Langfuse | LangSmith | Braintrust | Datadog LLM Observability | Arize Phoenix | Opik (Comet) | Helicone | Laminar | Weave (W&B) | MLflow |
|---|---|---|---|---|---|---|---|---|---|---|
| Self-hosting and licence | yes. "MIT License". An enterprise key adds project-level roles, retention policies, server-side masking, audit logs, SCIM. LF17 LF18 | partly. "Self-hosted LangSmith is an add-on to the Enterprise plan"; licence key. Source not open. LS17 LS18 | partly. Hybrid only: the data plane in your cloud, the control plane at Braintrust. "BYOC is only available on the Enterprise plan". Full self-host: not found. BT21 BT22 | no. Hosted only. The page for self-hosted logs ("BYOC Logs") does not name LLM Observability. DD20 DD22 | yes. "Elastic License 2.0 (ELv2)"; "free to self-host with no feature limitations". PX15 PX16 | yes. "Apache License Version 2.0"; "without user management features". OP13 OP20 | yes. Apache 2.0. Enterprise lists "On-prem deployment". docs unclear on who gets the Helm chart. HE12 HE17 HE5 | yes. Apache 2.0 (`LICENSE.md`). Signals and alerts "require an enterprise license key". LM12 LM17 | partly. Self-Managed with a "Weave-enabled license". The SDK is Apache 2.0; a licence for the trace server: not found. WV13 WV17 | yes. Apache 2.0. No paid features. ML14 ML18 |
| What you must run (full lists in section 4) | 6 parts: web, worker, Postgres, ClickHouse, Redis or Valkey, blob storage. LF17 LF19 | 7 app services, plus ClickHouse, Postgres, Redis, blob storage; on Kubernetes with Helm. LS17 LS18 | API service, Brainstore (writers, readers, fast readers), Postgres, Redis, object storage; on AWS, GCP or Azure with Terraform. BT23 BT24 | Nothing to host. An SDK; the Datadog Agent or agentless; or OTLP. DD8 DD23 | 1 container. SQLite inside it, or Postgres ("minimum supported PostgreSQL version is **14**"). PX17 PX19 | 8 parts: frontend, backend, python-backend, ClickHouse, ZooKeeper, MySQL, Redis, MinIO. OP14 OP15 | web, jawn, Postgres, ClickHouse, MinIO, Redis; plus the AI Gateway to proxy calls. An all-in-one image exists. HE16 HE13 | Light: 5 (frontend, app-server, Postgres, ClickHouse, Quickwit). Full: 7 (adds RabbitMQ, Valkey). LM13 LM14 | The W&B platform on Kubernetes (MySQL, Redis, object storage) plus a ClickHouse cluster, ClickHouse Keeper, an operator and the weave-trace service. WV13 WV14 | 1 server process, a SQL database (SQLite by default) and a place for files. ML14 ML15 ML16 |
| Minimum machine sizes in the docs | Web "2 CPU, 4 GiB Memory"; worker the same; Postgres the same; Redis "1 CPU, 1.5 GiB Memory"; ClickHouse "2 CPU, 8 GiB Memory". One test VM: "at least 4 cores, 16 GiB memory, 100 GiB disk". LF20 LF19 | "At least 16 vCPUs and 64GB of memory available"; ClickHouse "at least 4 vCPUs and 16GB"; "7000 IOPS and 1000 MiB/s". LS18 | Production: API "4+" × ("2+ vCPUs", "8GB+ RAM"); Postgres "8+ vCPUs", "64GB+ RAM", "1000GB+"; Brainstore readers "2+" × ("16 vCPUs", "64 GB RAM", NVMe "1024GB+"); writer "32 vCPUs", "128 GB RAM". BT21 | not applicable | not found | Services: development "4" vCPU / "8" GB, production "13" vCPU / "32" GB. ClickHouse: minimum 2 CPU / 8 GiB, production 32 / 128 GiB. OP17 | "4 vCPUs", "16 GB RAM", "100 GB disk space" (one node). HE15 | not found | Weave "Minimum production setup": ClickHouse 3 × (CPU "1, 4", memory "1Gi, 16Gi", "50Gi each"), Keeper 3, weave-trace 1 × ("4Gi, 8Gi"). Platform nodes: 3 × "12 cores", "96 GB". WV13 WV14 | not found |
| Scaling numbers in the docs | "For every ~100000 events per minute ... about 1GB of memory" for Redis. ClickHouse: "does not support a multi-shard cluster"; "minimum of 3 replicas for production". Cloud claim: "110B+ observations per month". LF20 LF21 LF17 | Load tiers: up to 10 / 100 / 1,000 / 10,000 runs per second. Tested: "100 runs ingested per second" with 40 reads per second. High tier: 50 backend replicas, 3-node ClickHouse. LS19 | No rate in the docs. "a single writer node is sufficient for production". BT21 | No rates. "3-5 minute delay" on the OTel path. DD23 | No numbers. Postgres for production; many Phoenix instances on one Postgres; a read replica. PX17 PX23 | One real setup: "4–6 million" traces a day, "~100 GB" a week, 5 TB on disk; ClickHouse "2 replicas, 1 shard" with "30 CPU cores, 230 GB memory per replica". OP17 | No numbers. A latency test calls the added time "negligible". Kafka profile "experimental". HE18 HE16 | No numbers. README: "20x trace compression". LM16 | No numbers. ClickHouse 3 replicas, 1 shard; "Increasing replicas requires data rebalancing". WV13 | No rate for open source. Client queue 1000: "When the queue is full, new traces will be discarded." SQLite has one writer. (Databricks only: "200 traces per second per workspace". ML20) ML13 ML17 |
| Pricing unit (hosted) | "units": traces + observations + scores (the unit page adds "Facet Summaries"). No seat price. LF22 LF23 | Traces (base and extended), plus seats. LS23 LS3 | GB of "processed data" at ingest, plus scores. No seat price. BT26 BT7 | LLM spans: "a single request to an LLM provider". DD20 DD19 | not found for Phoenix Cloud. The price page is for Arize AX (spans and GB). PX20 | Spans. OP4 | Requests and GB of storage; "Usage-based pricing applies". The rates are not in the page text we could read. HE5 | GB of data, "billed after compression". LM4 LM11 | MB of "Weave data ingestion" (plus storage GB). WV15 | none (open source). A price for a hosted MLflow: not found (the Databricks price page refused the read). ML14 |
| Free tier | Hobby: "50k units / month", 2 users, 30 days data access. LF22 | Developer: "$0 / seat per month", "1 seat", "Up to 5k base traces / mo". LS23 | Starter "$0": "1 GB / month", 10k scores, "14-day retention", "Unlimited users". BT26 BT7 | "40k LLM spans are free." DD19 | Self-hosted Phoenix is free. Phoenix Cloud: not found. (AX Free: "25k spans per month", "1 GB per month", "Retention 15 days".) PX15 PX20 | Free cloud: "25k spans per month", "Up to 10 team members", "60-day data retention". OP4 | Hobby: "10,000 free requests", "1 GB storage", "1 seat, 1 organization", "7 days". HE5 | Free: "1 GB data", "7 day data access", "1 project", "1 seat". Ingest stops at 1 GB. LM4 LM11 | Free: "1 GB/mo" of Weave data ingestion; storage "5 GB/mo". WV15 | Open source is free. |
| Paid plans and overage | Core "$29/month", Pro "$199/month", Enterprise "$2,499/month", each with 100k units. Then "$8.00 / 100k units" (100k to 1M), "$7.00" (1M to 10M), "$6.50" (10M to 50M), "$6.00" (50M+). Teams add-on "$300/month". LF22 | Plus "$39 / seat per month", "Up to 10k base traces / mo, then pay-as-you-go". The page's calculator: "0.005 LSU / additional trace" and "$1.00 / LSU" (that is $5 per 1,000 traces, my arithmetic). A price split for base and extended traces: not found. LS23 | Pro "$249 / month": 5 GB then "+$3/GB"; 50k scores then "$1.50 per 1,000"; Starter overage "+$4/GB" and "$2.50 per 1,000". Retention past 30 days: "$0.50/GB/mo". BT26 BT7 | "For first 100k LLM spans, per month": $160 / $200 / $240 (annual / month-to-month / on-demand). Then "Per 10K LLM spans, per month": $3.50 / $4.20 / $5 (15-day); 30-day $5 / $5.70 / $6.50; 60-day $6.50 / $7.20 / $8; 90-day $7.50 / $8.20 / $9. DD19 | not found for Phoenix Cloud. (AX Pro: "$50 per month", "50k spans per month", "10 GB per month", "Retention 30 days".) PX20 | Pro "$19" "Per month": "100k spans per month", "Up to 50 team members"; then "$5/100k spans"; retention to 400 days "$29/100k spans". OP4 | Pro "$79" per month, Team "$799" per month, "Unlimited seats"; overage rates: not found. HE5 | Pro "$30": "3 GB data included", "then $2 / GB", 3 months. Scale "$250": "100 GB data included", "then $1 / GB", 1 year. LM4 | Pro "Starts at $60/month": "1.5 GB/mo", then "$0.10/MB". Enterprise: "$0.20/MB". Storage "$0.03/GB". WV15 | not applicable |
| Storage and ingest limits | Cloud: "5MB per request and 5MB per response". Ingest calls: "1,000 req/min" / "4,000 req/min" / "20,000 req/min" by plan. Self-hosted media default 1 GB. Span, attribute and text search limits: not found. LF15 LF28 | "Each trace is limited to a maximum of 25,000 runs." Per hour: "50,000 events" / "250,000 events" / "500,000 events" and "500MB" / "2.5GB" / "5.0GB" by plan. A payload size limit: not in the official docs (a forum user reports 20 MB per request; self-hosted Helm default 25MB). LS3 LS26 LS27 | "Per-span payload size ... 20 MB". OTLP endpoint: "10 MB request payload limit". BT7 BT27 | "A span event is capped at 5 MB." Spans "no more than 24 hours old". "Free text queries are limited to the first 20,500 characters". DD21 DD17 DD18 | not found | "~20 MB" per input or output field; request "~50 MB compressed" and "~256 MB uncompressed"; "`10,000` events/minute per user". OP18 OP12 | Body size: not found. Ingest by plan: "10 logs/min", "1,000 logs/min", "15,000 logs/min", "30,000 logs/min". HE5 | Self-hosted: "HTTP_PAYLOAD_LIMIT (default 5 MiB) and GRPC_PAYLOAD_LIMIT (default 25 MiB)". Cloud: ingest stops at the plan's GB. Search limits: not found. LM18 LM11 | No number. "Weave sometimes truncates large trace data objects." WV16 | Open source: none found. Text search is `trace.text LIKE '%...%'`, SQL store only, not for archived payloads. (Databricks only: "100,000" traces per experiment. ML19) ML11 |

Counts for area C (they match the cells above):
- Self-hosting: yes 6 of 10 (LF, PX, OP, HE, LM, ML); partly 3, only with a paid licence (LS, BT, WV); no 1 (DD).
  Of the 6, 5 have an MIT or Apache 2.0 licence (LF, OP, HE, LM, ML) and 1 has the Elastic License 2.0 (PX).
- ClickHouse is a required part in 6 of the 9 products that can be self-hosted in some form (LF, LS, OP, HE, LM, WV).
  The other 3: BT (its own engine), PX and ML (a SQL database).
- The smallest full install: 1 process for PX and ML; 5 or more parts for LF (6), OP (8), HE (6), LM (5 light, 7 full).
- Minimum machine sizes are in the docs for 6 of 10 (LF, LS, BT, OP, HE, WV); not found 3 (PX, LM, ML); not applicable 1 (DD).
- A real ingest rate in the docs: 2 of 10 (LS: runs per second by tier; OP: traces per day of one setup). The rest
  give sizing rules or nothing.
- Pricing unit: a count of events for 5 (LF units, LS traces, DD LLM spans, OP spans, HE requests); data size for 3
  (BT GB, LM GB, WV MB); not found 1 (PX cloud); none 1 (ML). Only LS has a price per seat.
- A stated size limit in bytes for one span or request: 5 of 10 (LF 5 MB, BT 20 MB, DD 5 MB, OP ~20 MB per field,
  LM 5 MiB and 25 MiB when self-hosted). LS states a count (25,000 runs per trace) and hourly limits, not a size.
  No size number: 4 (PX, HE, WV, ML).

---

## 4. What you must run to self-host (per product)

**Langfuse** (LF17, LF19, LF20, LF21, LF27)
- Langfuse web
- Langfuse worker
- PostgreSQL ("PostgreSQL 16 is recommended and the minimum PostgreSQL version is 15" for v4)
- ClickHouse ("currently a required component"; single shard only; 3 replicas for production)
- Redis or Valkey ("At least version 7 is required")
- S3 or other blob storage (MinIO or SeaweedFS when you have none)
- Optional: AI Gateway (beta). On Kubernetes with ClickHouse in the chart: also the ClickHouse operator and Keeper.
- Docker Compose "is for local use and for a single test VM".

**LangSmith** (Enterprise licence; LS17, LS18, LS20, LS21)
- frontend (Nginx), backend, platform backend, queue, ingest queue, playground, ACE backend
- ClickHouse ("We only support ClickHouse 23.9 or later" for an external one)
- PostgreSQL 14 or later
- Redis 6.2 or Valkey 8
- Blob storage (the chart puts in RustFS when you have none)
- Optional: SmithDB (needs "a dedicated PostgreSQL 18 or later database" and its own bucket)
- Kubernetes and Helm are the install path. Unless air-gapped, the cluster must reach a LangChain host to check the licence.

**Braintrust** (Enterprise, hybrid only; BT21, BT23, BT24)
- API service (Node.js)
- Brainstore: writer nodes, reader nodes, fast reader nodes (local NVMe disks)
- PostgreSQL ("15+" for tests, "17+" for production)
- Redis ("7+")
- Object storage (S3, Cloud Storage, or Azure Storage)
- Optional: Braintrust Gateway
- On AWS the Terraform module also makes about 30 Lambda functions, CloudFront, a load balancer and KMS keys.
- The control plane (the web app and its database) stays at Braintrust.

**Datadog LLM Observability**: cannot be self-hosted. You run the SDK, and the Datadog Agent or the agentless mode, or you send OTLP (DD8, DD23).

**Arize Phoenix** (PX17, PX19)
- One Phoenix container (UI and OTLP on port 6006, gRPC on 4317)
- A database: SQLite in a file (default), or PostgreSQL 14 or later for production
- Also runs with `pip install arize-phoenix` and `phoenix serve`.

**Opik** (OP14, OP15, OP16)
- frontend (Nginx), backend (Java), python-backend
- ClickHouse (`clickhouse/clickhouse-server:26.3.62.3-alpine` in the compose file)
- ZooKeeper (`zookeeper:3.9.7`)
- MySQL (`mysql:8.4.2`)
- Redis (`redis:7.2.4-alpine3.19`)
- MinIO
- Optional: guardrails backend; OTel collector and Jaeger
- Docker Compose "is not meant for production deployments"; for production the Helm chart (ClickHouse under the Altinity operator).

**Helicone** (HE13, HE14, HE16)
- web (dashboard), jawn (API)
- PostgreSQL (`postgres:17.4`)
- ClickHouse (`clickhouse/clickhouse-server:24.3.13.40`)
- MinIO (or S3)
- Redis
- The AI Gateway next to it, to proxy model calls ("Jawn no longer proxies LLM traffic")
- Optional: Kafka and ZooKeeper (compose comment: "experimental"); mail test server
- An all-in-one image exists (`helicone/helicone-all-in-one`); it "runs the dashboard and the Jawn API only".
- Kubernetes: charts for core, infrastructure (PostgreSQL, Redis, ClickHouse) and monitoring.

**Laminar** (LM13, LM14, LM15, LM20)
- Light compose file: frontend, app-server, PostgreSQL 16, ClickHouse 26.5, Quickwit 0.9.1
- Full compose file: the same plus RabbitMQ and Valkey 9.1
- Helm chart: frontend, app server and a consumer, PostgreSQL, ClickHouse, Redis, RabbitMQ, Quickwit (5 pods), and an S3-compatible bucket
- docs unclear on what is for production: the docs call the Helm chart "the full production stack"; the README says "we recommend using our managed platform or `docker compose -f docker-compose-full.yml up -d`".

**Weave** (needs a "Weave-enabled license"; WV13, WV14)
- The W&B platform on Kubernetes (the operator)
- MySQL 8.4
- Redis 7
- S3-compatible object storage
- For Weave: the Altinity ClickHouse operator, ClickHouse Keeper (3 replicas), a ClickHouse cluster (3 replicas, 1 shard), the weave-trace service
- docs unclear on the Kubernetes version: "Version 1.29 or later" (WV13) and "v1.34 or newer" (WV14).

**MLflow** (ML14, ML15, ML16, ML17)
- The tracking server (`mlflow server`)
- A backend store: "sqlite, postgresql, mysql, and mssql" (SQLite is the default since 3.7.0)
- An artifact store: a local folder, S3, Azure Blob, Google Cloud Storage and others
- Optional: Redis for the job queue when there are many server instances
- A Docker Compose file "provisions MLflow, PostgreSQL, and RustFS".

---

## 5. Where an embedded or single-binary store changes the picture

**This section is my view. It is not a finding.** It rests on the tables above and on one read of the docs.

1. Running it: 6 of the 9 self-hostable products need ClickHouse plus 4 or more other parts. Only Phoenix and MLflow start as one process, and neither has a text index (F22). One binary with a text index is an empty spot.
2. Small machines: stated minimums start near 4 cores and 16 GB (Langfuse test VM, Helicone). An open Magpie store holds about 7 MB (F25), so it fits a laptop, a CI job or a customer's VPC.
3. Deletes: one folder per tenant makes "delete this customer" a folder delete. Delete of one user id inside a tenant is the hard part; no product documents proof of removal, so a stated time plus a check command would stand out. It is not built or tested yet.
4. Regions: with an embedded store the data stays in the user's process or bucket. That answers "which region" without a certificate. It does not replace SOC 2 for a hosted service.
5. Retention: products sell it by plan. For a library it is a config value. It is cheap only when files follow time; F28 shows that random-order imports break this.
6. Price: 5 products bill per event and 3 by data size. A store has no event price. The fair test is their overage price against our storage and compute cost for the same data. We have not measured that.
7. Not given by an embedded store: roles, SSO, audit log, masking rules, scheduled export. They are server work, and they sit on the top plans, so buyers expect them from `magpie-server`.
8. Limits: products cap a span or request at 5 to 20 MB, or search only part of the text (Datadog: the first 20,500 characters). Magpie needs its own stated limits and a test; "no limit" is not a claim without a run.
9. Prompt tools ask little of the store: a prompt name and version on the span, and a fast filter on both.

---

## 6. Sources per product

All read on 2026-11-29.

**Langfuse**
- LF1: <https://langfuse.com/docs/prompt-management/features/link-to-traces>
- LF2: <https://langfuse.com/docs/prompt-management/features/playground>
- LF3: <https://langfuse.com/docs/administration/data-retention>
- LF4: <https://langfuse.com/docs/administration/data-deletion>
- LF5: <https://langfuse.com/docs/observability/features/masking>
- LF6: <https://langfuse.com/docs/administration/rbac>
- LF7: <https://langfuse.com/docs/administration/authentication-and-sso>
- LF8: <https://langfuse.com/docs/administration/scim-and-org-api>
- LF9: <https://langfuse.com/docs/administration/audit-logs>
- LF10: <https://langfuse.com/security> (also <https://langfuse.com/security/soc2>, <https://langfuse.com/security/hipaa>)
- LF11: <https://langfuse.com/security/data-regions>
- LF12: <https://langfuse.com/docs/api-and-data-platform/features/export-to-blob-storage>
- LF13: <https://langfuse.com/docs/api-and-data-platform/features/export-from-ui>
- LF14: <https://langfuse.com/docs/api-and-data-platform/features/public-api>
- LF15: <https://langfuse.com/faq/all/api-limits>
- LF16: <https://langfuse.com/docs/observability/features/environments>
- LF17: <https://langfuse.com/self-hosting>
- LF18: <https://langfuse.com/self-hosting/license-key>
- LF19: <https://langfuse.com/self-hosting/deployment/docker-compose>
- LF20: <https://langfuse.com/self-hosting/configuration/scaling>
- LF21: <https://langfuse.com/self-hosting/deployment/infrastructure/clickhouse>
- LF22: <https://langfuse.com/pricing>
- LF23: <https://langfuse.com/docs/administration/billable-units>
- LF24: <https://langfuse.com/docs/prompt-management/features/prompt-version-control>
- LF25: <https://langfuse.com/security/security-faq>
- LF26: <https://langfuse.com/pricing-self-host>
- LF27: <https://langfuse.com/self-hosting/deployment/infrastructure/cache> (also `.../infrastructure/postgres`)
- LF28: <https://langfuse.com/docs/observability/features/multi-modality>

**LangSmith**
- LS1: <https://docs.langchain.com/langsmith/prompt-engineering-concepts>
- LS2: <https://docs.langchain.com/langsmith/manage-prompts>
- LS3: <https://docs.langchain.com/langsmith/usage-and-billing>
- LS4: <https://docs.langchain.com/langsmith/data-purging-compliance>
- LS5: <https://docs.langchain.com/langsmith/mask-inputs-outputs>
- LS6: <https://docs.langchain.com/langsmith/redact-secrets>
- LS7: <https://docs.langchain.com/langsmith/abac>
- LS8: <https://docs.langchain.com/langsmith/administration-overview>
- LS9: <https://docs.langchain.com/langsmith/rbac>
- LS10: <https://docs.langchain.com/langsmith/user-management>
- LS11: <https://docs.langchain.com/langsmith/audit-logs>
- LS12: <https://trust.langchain.com>
- LS13: <https://docs.langchain.com/langsmith/regions-faq>
- LS14: <https://docs.langchain.com/langsmith/cloud>
- LS15: <https://docs.langchain.com/langsmith/data-export>
- LS16: <https://docs.langchain.com/langsmith/export-traces>
- LS17: <https://docs.langchain.com/langsmith/self-hosted>
- LS18: <https://docs.langchain.com/langsmith/kubernetes>
- LS19: <https://docs.langchain.com/langsmith/self-host-scale>
- LS20: <https://docs.langchain.com/langsmith/self-host-dependency-versions>
- LS21: <https://docs.langchain.com/langsmith/self-host-external-clickhouse>
- LS22: <https://docs.langchain.com/langsmith/self-host-smithdb-scale>
- LS23: <https://www.langchain.com/pricing>
- LS24: <https://docs.langchain.com/langsmith/billing>
- LS25: <https://docs.langchain.com/langsmith/self-host-ttl>
- LS26: <https://support.langchain.com/articles/9901468881-why-am-i-getting-failed-to-send-compressed-multipart-ingest-errors-in-langsmith> (support article: batch size, Helm default "25MB")
- LS27: <https://forum.langchain.com/t/eu-langsmith-tracing-runs-dropped-over-20mb-missing-image-previews-after-attachment-chunking/2717> (forum post by a user, not official; seen only through the search result text)

**Braintrust**
- BT1: <https://docs.braintrust.dev/evaluate/prompts/versions.md>
- BT2: <https://docs.braintrust.dev/deploy/environments.md>
- BT3: <https://docs.braintrust.dev/evaluate/prompts/use-in-code.md>
- BT4: <https://docs.braintrust.dev/evaluate/playgrounds.md>
- BT5: <https://docs.braintrust.dev/observe/examine-traces.md>
- BT6: <https://docs.braintrust.dev/admin/data-management/retention.md>
- BT7: <https://docs.braintrust.dev/reference/limits> (the same content is at `/plans-and-limits.md`)
- BT8: <https://docs.braintrust.dev/observe/view-logs.md>
- BT9: <https://docs.braintrust.dev/admin/projects.md>
- BT10: <https://docs.braintrust.dev/kb/deleting-logs-via-api-using-correct-row-ids.md>
- BT11: <https://docs.braintrust.dev/admin/data-management/protect-sensitive-data.md>
- BT12: <https://docs.braintrust.dev/admin/access-control/index.md>
- BT13: <https://docs.braintrust.dev/admin/authentication.md>
- BT14: <https://docs.braintrust.dev/admin/scim.md>
- BT15: <https://docs.braintrust.dev/admin/audit-logs.md>
- BT16: <https://docs.braintrust.dev/security.md>
- BT17: <https://trust.braintrust.dev>
- BT18: <https://docs.braintrust.dev/admin/organizations.md>
- BT19: <https://docs.braintrust.dev/admin/data-management/export.md>
- BT20: <https://docs.braintrust.dev/kb/btql-rate-limits.md>
- BT21: <https://docs.braintrust.dev/guides/self-hosting>
- BT22: <https://docs.braintrust.dev/admin/deployment/byoc>
- BT23: <https://docs.braintrust.dev/admin/deployment/architecture>
- BT24: <https://docs.braintrust.dev/admin/self-hosting/deploy>
- BT25: <https://docs.braintrust.dev/admin/self-hosting/configure/scaling>
- BT26: <https://www.braintrust.dev/pricing>
- BT27: <https://docs.braintrust.dev/kb/otlp-traces-endpoint-payload-limits.md>
- BT28: <https://docs.braintrust.dev/admin/self-hosting/configure/networking>

**Datadog LLM Observability**
- DD1: <https://docs.datadoghq.com/llm_observability/monitoring/prompt_tracking/>
- DD2: <https://docs.datadoghq.com/llm_observability/configure/prompt_management.md>
- DD3: <https://docs.datadoghq.com/llm_observability/improve/playground.md>
- DD4: <https://docs.datadoghq.com/llm_observability/data_security_and_rbac/>
- DD5: <https://docs.datadoghq.com/data_security/data_retention_periods/>
- DD6: <https://docs.datadoghq.com/account_management/delete_data/>
- DD7: <https://docs.datadoghq.com/security/sensitive_data_scanner/>
- DD8: <https://docs.datadoghq.com/llm_observability/instrumentation/sdk/>
- DD9: <https://docs.datadoghq.com/account_management/rbac/permissions/>
- DD10: <https://docs.datadoghq.com/account_management/rbac/data_access/>
- DD11: <https://docs.datadoghq.com/llm_observability/data_governance/access_control.md>
- DD12: <https://docs.datadoghq.com/account_management/audit_trail/>
- DD13: <https://docs.datadoghq.com/data_security/hipaa_compliance/> and <https://datadoghq.com/legal/hipaa-eligible-services>
- DD14: <https://trust.datadoghq.com/>
- DD15: <https://docs.datadoghq.com/getting_started/site/>
- DD16: <https://docs.datadoghq.com/llm_observability/evaluations/export_api/>
- DD17: <https://docs.datadoghq.com/llm_observability/instrumentation/api/>
- DD18: <https://docs.datadoghq.com/llm_observability/monitoring/querying/>
- DD19: <https://www.datadoghq.com/pricing/list/>
- DD20: <https://docs.datadoghq.com/llm_observability/>
- DD21: <https://docs.datadoghq.com/llm_observability/instrument/multimodal.md>
- DD22: <https://docs.datadoghq.com/cloudprem/>
- DD23: <https://docs.datadoghq.com/llm_observability/instrumentation/otel_instrumentation/>
- DD24: <https://docs.datadoghq.com/account_management/api-app-keys/>
- DD25: <https://www.datadoghq.com/security/> ("Datadog supports SAML-based single sign-on") and <https://docs.datadoghq.com/account_management/saml/>

**Arize Phoenix**
- PX1: <https://arize.com/docs/phoenix/prompt-engineering/overview-prompts/prompt-management>
- PX2: <https://arize.com/docs/phoenix/prompt-engineering/how-to-prompts/tag-a-prompt>
- PX3: <https://arize.com/docs/phoenix/tracing/how-to-tracing/add-metadata/instrumenting-prompt-templates-and-prompt-variables>
- PX4: <https://arize.com/docs/phoenix/prompt-engineering/overview-prompts/span-replay>
- PX5: <https://arize.com/docs/phoenix/settings/data-retention>
- PX6: <https://arize.com/docs/phoenix/self-hosting/features/authentication>
- PX7: <https://arize.com/docs/phoenix/tracing/how-to-tracing/advanced/masking-span-attributes>
- PX8: <https://arize.com/docs/phoenix/settings/access-control-rbac>
- PX9: <https://arize.com/docs/phoenix/settings/api-keys>
- PX10: <https://arize.com/trust-center/>
- PX11: <https://arize.com/docs/phoenix/self-hosting/security/privacy>
- PX12: <https://arize.com/docs/phoenix/tracing/how-to-tracing/importing-and-exporting-traces/extract-data-from-spans>
- PX13: <https://arize.com/docs/phoenix/tracing/how-to-tracing/importing-and-exporting-traces/retrieve-traces-via-cli>
- PX14: <https://arize.com/docs/phoenix/tracing/llm-traces/projects>
- PX15: <https://arize.com/docs/phoenix/self-hosting>
- PX16: <https://arize.com/docs/phoenix/self-hosting/license> and <https://raw.githubusercontent.com/Arize-ai/phoenix/main/LICENSE>
- PX17: <https://arize.com/docs/phoenix/self-hosting/architecture>
- PX18: <https://arize.com/docs/phoenix/self-hosting/configuration>
- PX19: <https://arize.com/docs/phoenix/self-hosting/deployment-options/docker>
- PX20: <https://arize.com/pricing/>
- PX21: <https://arize.com/docs/phoenix/sdk-api-reference/rest-api/api-reference/traces/delete-a-trace-by-identifier>
- PX22: <https://arize.com/docs/phoenix/llms.txt> (the index: REST pages to delete a span, a project, sessions)
- PX23: <https://arize.com/docs/phoenix/release-notes/04-2026/04-07-2026-postgresql-read-replica>
- PX24: <https://arize.com/docs/phoenix/prompt-engineering/overview-prompts/prompt-playground>

**Opik (Comet)**
- OP1: <https://www.comet.com/docs/opik/development/prompt-library/overview.md>
- OP2: <https://www.comet.com/docs/opik/development/prompt-library/getting-started.md>
- OP3: <https://www.comet.com/docs/opik/development/prompt-playground.md> and <https://www.comet.com/docs/opik/development/agent-playground.md>
- OP4: <https://www.comet.com/site/pricing/>
- OP5: <https://www.comet.com/docs/opik/administration/roles_and_permissions.md>
- OP6: <https://www.comet.com/docs/opik/administration/admin-dashboard/workspaces.md>
- OP7: <https://www.comet.com/docs/opik/production/gateway-guardrails/anonymizers.md>
- OP8: <https://www.comet.com/docs/opik/administration/data_anonymization.md>
- OP9: <https://www.comet.com/docs/opik/administration/authentication/overview.md>
- OP10: <https://trust.comet.com/>
- OP11: <https://www.comet.com/docs/opik/tracing/advanced/export-data.md>
- OP12: <https://www.comet.com/docs/opik/faq.md>
- OP13: <https://www.comet.com/docs/opik/self-host/overview>
- OP14: <https://raw.githubusercontent.com/comet-ml/opik/main/deployment/docker-compose/docker-compose.yaml>
- OP15: <https://www.comet.com/docs/opik/self-host/architecture>
- OP16: <https://www.comet.com/docs/opik/self-host/local_deployment> and <https://www.comet.com/docs/opik/self-host/kubernetes>
- OP17: <https://www.comet.com/docs/opik/self-host/scaling>
- OP18: <https://www.comet.com/docs/opik/tracing/log_multimodal_traces>
- OP19: <https://www.comet.com/docs/opik/llms.txt> (the index: REST pages `traces/delete-trace-by-id`, `traces/delete-traces`, `spans/delete-span-by-id`, `projects/delete-project-by-id`)
- OP20: <https://raw.githubusercontent.com/comet-ml/opik/main/LICENSE>
- OP21: <https://www.comet.com/docs/opik/self-host/clickhouse-tiered-storage-ttl.md>
- OP22: <https://www.comet.com/docs/opik/guardrails/guardrails.md>

**Helicone**
- HE1: <https://docs.helicone.ai/features/advanced-usage/prompts/overview.md>
- HE2: <https://docs.helicone.ai/gateway/prompt-integration.md>
- HE3: <https://docs.helicone.ai/helicone-headers/header-directory.md>
- HE4: <https://docs.helicone.ai/guides/cookbooks/replay-session.md>
- HE5: <https://www.helicone.ai/pricing>
- HE6: <https://docs.helicone.ai/features/advanced-usage/omit-logs>
- HE7: <https://docs.helicone.ai/llms.txt> (the index: no delete call for requests or users) and <https://docs.helicone.ai/rest/user/post-v1userquery.md>
- HE8: <https://docs.helicone.ai/references/data-autonomy.md>
- HE9: <https://docs.helicone.ai/guides/cookbooks/etl.md>
- HE10: <https://docs.helicone.ai/features/hql.md>
- HE11: <https://docs.helicone.ai/rest/request/post-v1requestquery-clickhouse.md>
- HE12: <https://docs.helicone.ai/getting-started/self-host/overview.md>
- HE13: <https://docs.helicone.ai/getting-started/self-host/docker.md>
- HE14: <https://docs.helicone.ai/getting-started/self-host/kubernetes.md>
- HE15: <https://docs.helicone.ai/getting-started/self-host/cloud.md>
- HE16: <https://raw.githubusercontent.com/Helicone/helicone/main/docker/docker-compose.yml>
- HE17: <https://raw.githubusercontent.com/Helicone/helicone/main/LICENSE> and <https://raw.githubusercontent.com/Helicone/helicone/main/README.md>
- HE18: <https://docs.helicone.ai/references/latency-affect.md>
- HE19: <https://docs.helicone.ai/features/advanced-usage/llm-security.md>

**Laminar**
- LM1: <https://laminar.sh/docs/tracing/agent-versions.md>
- LM2: <https://laminar.sh/docs/playground.md>
- LM3: <https://laminar.sh/docs/debugger/introduction.md>
- LM4: <https://laminar.sh/pricing>
- LM5: <https://laminar.sh/docs/platform/audit-log.md>
- LM6: <https://laminar.sh/docs/platform/pii-redaction.md>
- LM7: <https://laminar.sh/docs/sdk/observe.md>
- LM8: <https://laminar.sh/docs/projects/introduction.md>
- LM9: <https://laminar.sh/docs/self-hosting/configuration.md>
- LM10: <https://laminar.sh/docs/platform/sql-editor.md> and <https://laminar.sh/docs/api-reference/sql/query-project-data.md>
- LM11: <https://laminar.sh/docs/platform/usage-limits.md>
- LM12: <https://laminar.sh/docs/hosting-options>
- LM13: <https://raw.githubusercontent.com/lmnr-ai/lmnr/main/docker-compose.yml>
- LM14: <https://raw.githubusercontent.com/lmnr-ai/lmnr/main/docker-compose-full.yml>
- LM15: <https://laminar.sh/docs/self-hosting/kubernetes.md>
- LM16: <https://raw.githubusercontent.com/lmnr-ai/lmnr/main/README.md>
- LM17: <https://raw.githubusercontent.com/lmnr-ai/lmnr/main/LICENSE.md>
- LM18: <https://laminar.sh/docs/sdk/batching.md>
- LM19: <https://laminar.sh/docs/platform/search.md>
- LM20: <https://laminar.sh/docs/self-hosting/docker-compose.md>
- LM21: <https://laminar.sh/docs/llms.txt>

**Weave (W&B)**
- WV1: <https://docs.coreweave.com/products/wandb/weave/guides/core-types/prompts-version>
- WV2: <https://docs.coreweave.com/weave/guides/tools/playground>
- WV3: <https://docs.coreweave.com/weave/guides/tracking/trace-ttl> (answers "Access Restricted")
- WV4: <https://docs.wandb.ai/weave/guides/tracking/update-call.md>
- WV5: <https://docs.wandb.ai/weave/guides/tracking/querying-calls.md>
- WV6: <https://docs.coreweave.com/weave/guides/tracking/redact-pii>
- WV7: <https://docs.coreweave.com/products/wandb/platform/hosting/privacy-settings>
- WV8: <https://docs.coreweave.com/products/wandb/platform/hosting/iam/access-management/manage-organization>
- WV9: <https://docs.coreweave.com/products/wandb/platform/hosting/iam/api-keys> and <https://docs.coreweave.com/products/wandb/platform/hosting/iam/service-accounts>
- WV10: <https://docs.coreweave.com/products/wandb/platform/hosting/monitoring-usage/audit-logging>
- WV11: <https://wandb.ai/site/security/>
- WV12: <https://docs.coreweave.com/weave/reference/service-api>
- WV13: <https://docs.coreweave.com/weave/guides/platform/weave-self-managed>
- WV14: <https://docs.coreweave.com/products/wandb/platform/hosting/self-managed/ref-arch>
- WV15: <https://www.coreweave.com/forge-pricing> (wandb.ai/site/pricing sends you here)
- WV16: <https://docs.coreweave.com/weave/details/limits>
- WV17: <https://raw.githubusercontent.com/wandb/weave/master/LICENSE>
- WV18: <https://docs.coreweave.com/weave/guides/platform>
- WV19: <https://docs.coreweave.com/products/wandb/platform/hosting/hosting-options/dedicated-cloud>
- WV20: <https://docs.wandb.ai/weave/reference/python-sdk/trace/weave_client.md>

**MLflow**
- ML1: <https://mlflow.org/docs/latest/genai/prompt-registry/> and <https://mlflow.org/docs/latest/genai/prompt-registry/manage-prompt-lifecycles-with-aliases/>
- ML2: <https://mlflow.org/docs/latest/genai/prompt-registry/use-prompts-in-apps>
- ML3: <https://mlflow.org/docs/latest/genai/prompt-registry/playground/>
- ML4: <https://mlflow.org/docs/latest/genai/tracing/observe-with-traces/archive-traces/>
- ML5: <https://mlflow.org/docs/latest/genai/tracing/observe-with-traces/delete-traces/>
- ML6: <https://mlflow.org/docs/latest/genai/tracing/observe-with-traces/masking/>
- ML7: <https://mlflow.org/docs/latest/self-hosting/security/basic-http-auth/>
- ML8: <https://mlflow.org/docs/latest/self-hosting/security/role-based-access-control/>
- ML9: <https://mlflow.org/docs/latest/self-hosting/security/sso/>
- ML10: <https://mlflow.org/docs/latest/self-hosting/workspaces/>
- ML11: <https://mlflow.org/docs/latest/genai/tracing/search-traces/>
- ML12: <https://mlflow.org/docs/latest/genai/tracing/opentelemetry/>
- ML13: <https://mlflow.org/docs/latest/genai/tracing/prod-tracing/>
- ML14: <https://mlflow.org/docs/latest/self-hosting/>
- ML15: <https://mlflow.org/docs/latest/self-hosting/architecture/backend-store/>
- ML16: <https://mlflow.org/docs/latest/self-hosting/architecture/artifact-store/>
- ML17: <https://mlflow.org/docs/latest/self-hosting/architecture/tracking-server/>
- ML18: <https://raw.githubusercontent.com/mlflow/mlflow/master/LICENSE.txt>
- ML19: <https://docs.databricks.com/aws/en/resources/limits>
- ML20: <https://docs.databricks.com/aws/en/mlflow3/genai/tracing/trace-unity-catalog>
- ML21: <https://mlflow.org/docs/latest/genai/tracing/lightweight-sdk/>

---

## 7. Not found, and where the docs disagree

Not found (the pages read do not say it):
- LangSmith: how a trace is linked to a prompt commit; opening a run in the playground; export from the UI;
  delete of a whole project; an official payload size limit; the overage price split for base and extended traces.
- Datadog: any way to delete LLM Observability data yourself; export from the UI; API rate limits; a list of the
  Sensitive Data Scanner patterns for LLM spans; what evaluations cost.
- Phoenix: Phoenix Cloud plans, prices and retention (the price page is only Arize AX; one other site gives
  numbers for Phoenix Cloud, and we could not confirm them on an Arize page, so they are not in the table);
  machine sizes; any size limit; delete time; audit log; data region.
- Opik: delete time; API key scopes; audit log; a retention setting for self-hosted installs; text search limits.
- Helicone: any delete call for requests or users; role names; what the plan retention deletes; the usage-based
  rates (the text is not in the page source we could read); body size limits; audit log.
- Laminar: how to delete a trace; what happens to data after the "data access" time; machine sizes; ingest
  rates; search limits; data region; SSO plan.
- Weave: retention (the TTL page is closed); delete by filter; the export format names; any size or rate limit
  with a number; a licence for the trace server; the definition of "data ingestion" on the price page.
- MLflow: machine sizes; REST read calls for traces (on the pages read); an audit log; `mlflow gc` for traces;
  any price for a hosted MLflow.
- Braintrust: delete time; ISO 27001; spans per second in the docs; a general request size for SDK ingest.
- Langfuse: a "do not store inputs" switch; a limit for one span or attribute; text search limits.

Docs unclear (two pages disagree):
- Datadog retention: "A retention add-on extends this to 30, 60, or 90 days" (DD4) and "determined by customer plan" (DD5).
- LangSmith: retention at organization level "will be available soon" (LS8) and an organization API for it (LS4);
  the rate limit of `DELETE /sessions`: 30 per minute (LS3) and "10 / 60" (LS14).
- Braintrust: can API keys be limited to projects? Yes (BT16), no (BT13). F22 read the text index as "opt-in per
  project"; the architecture page now says full-text search "is a built-in query path" (BT23).
- Opik: API rate limits "Unlimited" (OP4) and 2,000 requests per minute (OP12); RBAC in all organizations (OP5)
  and RBAC only under Enterprise (OP4); UI export CSV only (OP11) and CSV or JSON (OP4).
- Phoenix: cleanup "weekly by default" and "the same hourly sweep" on one page (PX5); "fully open-source" on the
  licence page and the Elastic License 2.0 in the file (PX16).
- Helicone: the Helm chart is open (HE14) and you must ask for it (HE17); Enterprise retention "Forever" and
  "Configurable retention" (HE5).
- Laminar: which install is for production, Helm (LM20) or the full compose file (LM16); data billed "after
  compression" and "after dedup" (LM4).
- Weave: Kubernetes "1.29 or later" (WV13) and "v1.34 or newer" (WV14).
- MLflow: the default local store, `mlruns` (architecture overview) and SQLite since 3.7.0 (ML14).
- Langfuse: the billing unit on the price page (traces, observations, scores) and on the unit page (also "Facet
  Summaries") (LF22, LF23).

---

## 8. What was checked twice, and the limits of this file

I read the raw page text myself (not through a helper) for these facts, and they match the cells:
- Langfuse: plan prices and the four overage steps; API rate limits; "5MB per request"; "within 15 minutes";
  retention "minimum of 3 days" and what it deletes; minimum machine sizes; "server-side data masking" in the
  enterprise key list; "110B+ observations per month".
- LangSmith: 14 / 180 / 400 days; 25,000 runs per trace; hourly event and data limits; "within 6 hours";
  "$39 / seat"; 5k and 10k base traces; "0.005 LSU / additional trace" and "$1.00 / LSU".
- Braintrust: "$249", GB and score prices; retention by plan; "20 MB"; "10,000 operations per 10 seconds".
- Datadog: the price list lines and the three billing columns; "40k LLM spans are free"; retention table;
  "20,500 characters"; "24 hours"; the trust center names SOC 2, ISO/IEC 27001, GDPR, HIPAA.
- Opik: plan lines and overage; the 90-day rule for unused Free workspaces; FAQ rate limits; the REST delete
  pages in the index. Note: the same price page also shows plans of Comet's other product (per user, training
  hours). Those lines are not Opik prices.
- Helicone: plan prices, retention row, ingest and API rows; no delete call in the REST index.
- Laminar: plan prices, GB, "data access"; the licence file (Apache 2.0).
- Weave: "$0.10/MB" and "$0.20/MB", "1 GB/mo" and "1.5 GB/mo"; the limits page; delete and export pages.
- MLflow: the prompt link to a trace; the delete page.
- Phoenix: the REST page "Delete a trace by identifier"; the price page has no Phoenix Cloud plan.

Limits:
- One day, public pages only. Docs change. Prices are list prices.
- Most cells rest on one read of one page by a helper. "not found" is a statement about the pages we read.
- We ran no product, so no claim here is tested: every "yes" means "the docs say so".
- Datadog facts marked Datadog-wide are about the whole platform, not only LLM Observability.
- MLflow is the open-source project. Databricks facts are marked.
- Phoenix is the open-source tool. Arize AX facts are marked.
