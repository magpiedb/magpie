# 4. How much each product is used, and what users complain about

Ticket ANU-55. Read date for every fact: **2026-11-29**. Public sources only. No product was run.

## How this was made

- GitHub numbers: the public GitHub API (repo data, issue search, discussion search), read on 2026-11-29.
- Downloads: `pypistats.org/api/packages/<name>/recent` (last month) and `api.npmjs.org/downloads/point/last-week/<name>` (week 2026-11-22 to 2026-11-28).
- Complaints: GitHub issues and discussions of the products, the public LangChain forum (`forum.langchain.com`), Hacker News (Algolia search API), vendor docs for limits.
- Raw search output is in `/tmp/market/raw4/` (not part of the report).

**Limits. Read these first.**

1. **Reddit: zero sources.** Reddit refused both a direct read (HTTP 403) and the search tool ("not accessible to our user agent"). I did not work around it.
2. **Closed products have few public places to complain.** Datadog and Braintrust have no public tracker for the platform. LangSmith has a public forum. So the counts below show where users can speak in public, not which product is worst.
3. **Langfuse has the most sources.** It has the most stars and downloads of the open products (section 1) and a busy public tracker (2,538 issues opened since 2025-01-01, GitHub search). It does not mean Langfuse is the worst product.
4. A "source" is one issue, one discussion thread, one forum thread or one Hacker News comment. Each source is counted in one theme only.
5. **16 of the 97 sources are marked †.** † means GitHub shows the author with a role in that repo (member, collaborator or contributor): staff, or an outside user who has sent code. They are public proof of a problem, but some are not user complaints. Three Phoenix ones say they were written from Phoenix Cloud's own logs.
6. "Fixed" means the issue is closed with a merged pull request or a maintainer reply that names the fix. I did not test any fix.

---

# HALF 1: how much each product is used

## 1.1 GitHub (open-source products only)

Source for each row: `https://github.com/<repo>` and the GitHub API. "Open issues" counts issues only, not pull requests. "Contributors" is the API contributor list with anonymous ones.

| product | repo | stars | open issues | contributors | last release (date) |
|---|---|---|---|---|---|
| Langfuse | [langfuse/langfuse](https://github.com/langfuse/langfuse) | 37,973 | 343 | 239 | v4.88.0 (2026-11-26) |
| LangSmith | closed product. SDK only: [langchain-ai/langsmith-sdk](https://github.com/langchain-ai/langsmith-sdk) (archived 2026-10-16) | 1,084 | 108 | 111 | v0.14.9 (2026-10-15). New repos: [langsmith-python](https://github.com/langchain-ai/langsmith-python) v0.16.2 (2026-11-24, 30 stars), [langsmith-javascript](https://github.com/langchain-ai/langsmith-javascript) v0.14.0 (2026-11-23, 22 stars) |
| Braintrust | closed product. SDK only: [braintrustdata/braintrust-sdk-javascript](https://github.com/braintrustdata/braintrust-sdk-javascript) | 33 | 52 | 87 | 2026-11-11 (a sub-package tag). Also [autoevals](https://github.com/braintrustdata/autoevals): 1,089 stars |
| Datadog LLM Observability | closed product | not applicable | not applicable | not applicable | not applicable |
| Arize Phoenix | [Arize-ai/phoenix](https://github.com/Arize-ai/phoenix) | 12,478 | 1,116 | 288 | arize-phoenix-v22.1.0 (2026-11-26) |
| Opik (Comet) | [comet-ml/opik](https://github.com/comet-ml/opik) | 23,527 | 91 | 207 | 2.3.7 (2026-11-27) |
| Helicone | [Helicone/helicone](https://github.com/Helicone/helicone) | 6,297 | 65 | 103 | v2025.08.21-1 (2025-08-21). Last commit 2026-11-17 |
| Laminar | [lmnr-ai/lmnr](https://github.com/lmnr-ai/lmnr) | 3,533 | 80 | 35 | v0.3.5 (2026-11-27) |
| Weave (W&B) | [wandb/weave](https://github.com/wandb/weave) (SDK; the trace server left this repo on 2026-10-13, see FINDINGS F22) | 1,151 | 104 | 123 | v0.54.1 (2026-11-05) |
| MLflow | [mlflow/mlflow](https://github.com/mlflow/mlflow) (all of MLflow, not only tracing) | 29,014 | 1,504 | 1,299 | v3.18.0 (2026-11-04) |
| *eval tool:* Promptfoo | [promptfoo/promptfoo](https://github.com/promptfoo/promptfoo) | 27,806 | 186 | 405 | newest GitHub release object is `code-scan-action-0.2.3` (2026-11-18); main package release date not read |
| *eval tool:* DeepEval | [confident-ai/deepeval](https://github.com/confident-ai/deepeval) | 19,731 | 365 | 351 | python-v4.2.4 (2026-09-22) |
| *eval tool:* Ragas | [vibrantlabsai/ragas](https://github.com/vibrantlabsai/ragas) (GitHub redirects from `explodinggradients/ragas`; reason not found) | 16,469 | 295 | 251 | v0.4.4 (2026-11-14) |
| *eval tool:* Inspect AI | [UKGovernmentBEIS/inspect_ai](https://github.com/UKGovernmentBEIS/inspect_ai) | 3,365 | 432 | 410 | 0.3.292 (2026-11-23) |

## 1.2 Package downloads

PyPI = last month, from [pypistats.org](https://pypistats.org/packages/langfuse) (replace the name in the link). npm = last week, from `https://api.npmjs.org/downloads/point/last-week/<name>`. Downloads count CI machines and mirrors too. They are not users.

| product | PyPI package: downloads last month | npm package: downloads last week | what makes the number too high or too low |
|---|---|---|---|
| Langfuse | `langfuse`: 31,163,392 | `@langfuse/core`: 4,757,859; `@langfuse/tracing`: 4,220,026; `@langfuse/otel`: 3,942,712; `@langfuse/client`: 2,608,842; `langfuse` (old): 1,833,615 | The npm packages depend on each other, so do not add them. `litellm` has `langfuse` only as an optional extra ([PyPI metadata](https://pypi.org/pypi/litellm/json)). |
| LangSmith | `langsmith`: 94,578,387 | `langsmith`: 9,396,436 | **Too high as a measure of LangSmith use.** `langchain-core` 1.8.5 requires `langsmith` ([PyPI metadata](https://pypi.org/pypi/langchain-core/json)); `@langchain/core` 1.5.1 depends on it ([npm metadata](https://registry.npmjs.org/@langchain/core/latest)). Every LangChain install pulls it. |
| Braintrust | `braintrust`: 8,142,970; `autoevals`: 4,800,454 | `braintrust`: 2,047,344; `autoevals`: 510,532 | no known cause found |
| Datadog LLM Observability | no own package. `ddtrace`: 45,934,188 (all of Datadog APM) | `dd-trace`: 12,500,720 (all of Datadog APM) | **Not a measure of the LLM product.** Share for LLM Observability: not found. |
| Arize Phoenix | `arize-phoenix` (the server): 556,290; `arize-phoenix-otel`: 2,026,134; `arize-phoenix-client`: 1,251,914; `openinference-instrumentation`: 11,591,244 | `@arizeai/phoenix-otel`: 102,648; `@arizeai/phoenix-client`: 87,957; `@arizeai/openinference-semantic-conventions`: 653,112; `@arizeai/openinference-core`: 436,763 | OpenInference packages are also used to send data to other products, so they are too high for Phoenix. |
| Opik (Comet) | `opik`: 2,644,653 | `opik`: 50,175 | none found |
| Helicone | `helicone-helpers`: 45,306; `helicone`: 1,062 | `@helicone/helpers`: 22,662; `@helicone/async`: 128 | **Too low.** Helicone is used as a proxy (a changed base URL), with no SDK. |
| Laminar | `lmnr`: 4,455,018 | `@lmnr-ai/lmnr`: 102,026 | The PyPI number is high next to 3,533 stars. Cause not found (`browser-use` 1.0.9 does not require it, [PyPI metadata](https://pypi.org/pypi/browser-use/json)). Treat with care. |
| Weave (W&B) | `weave`: 730,530 (`wandb`, the whole W&B client: 19,581,791) | `weave`: 214,438 | `wandb` is mostly model-training use, not Weave. |
| MLflow | `mlflow-tracing`: 18,761,763; `mlflow`: 23,417,338; `mlflow-skinny`: 29,162,490 | `mlflow-tracing`: 14,919 | **Too high for tracing.** `mlflow` 3.18.0 requires `mlflow-tracing` ([PyPI metadata](https://pypi.org/pypi/mlflow/json)), and most MLflow use is classic ML. Tracing share: not found. |
| *eval:* Promptfoo | `promptfoo`: 15,751 | `promptfoo`: 1,047,406 | npm is the main package. |
| *eval:* DeepEval | `deepeval`: 3,260,358 | `deepeval-ts`: 1,662 | |
| *eval:* Ragas | `ragas`: 1,218,598 | not found | |
| *eval:* Inspect AI | `inspect-ai`: 3,531,730 | not applicable | |

## 1.3 What the vendors say (all "vendor says", not checked)

| product | vendor says (quote) | link |
|---|---|---|
| Langfuse | "Used by 50,000+ companies". "65M+ SDK installs per month". "38M+ Docker pulls". "Trusted by 21 of the Fortune 50 and 129 of the Fortune 500". The page has no date. | [langfuse.com/press](https://langfuse.com/press) |
| LangSmith | "More than 7,000 organizations already rely on LangSmith". "Clay uses LangSmith to monitor hundreds of millions of agent runs per month". Traces per month for all of LangSmith: not found. | [langchain.com/blog/series-c](https://www.langchain.com/blog/series-c) (2026-11-13) |
| Braintrust | Names customers: "Notion, Replit, Cloudflare, Ramp, and Dropbox". Usage numbers on the pages read: not found. | [braintrust.dev/blog/announcing-series-b](https://www.braintrust.dev/blog/announcing-series-b) (2026-02-17) |
| Datadog LLM Observability | "trusted by 60% of the Fortune 500 and leading AI labs". The page text was cut when read; other numbers on it are not verified. Customers of the LLM product alone: not found. | [datadoghq.com/product/ai/llm-observability](https://www.datadoghq.com/product/ai/llm-observability/) |
| Arize Phoenix | Phoenix page: "3M+" "Downloads Monthly", "10k+" "GitHub Stars", "22M+" "OTEL Instrumentation Monthly Downloads". Arize home page: "1 Trillion" "spans processed", "5 Million" "downloads per month". **Docs unclear** on downloads (3M+ on one page, 5 Million on the other; they may count different packages). | [arize.com/phoenix](https://arize.com/phoenix), [arize.com](https://arize.com/) |
| Opik (Comet) | No usage number. Customer logos on the page (names from logo files): AssemblyAI, NatWest, Uber, Netflix, Etsy, Autodesk and others. | [comet.com/site/products/opik](https://www.comet.com/site/products/opik/) |
| Helicone | not found. Helicone's own post about the sale now returns HTTP 404. | [helicone.ai/blog/joining-mintlify](https://www.helicone.ai/blog/joining-mintlify) (404 on 2026-11-29) |
| Laminar | No usage number. One customer quote: "We run millions of agent sessions in our cloud" (Browser Use). | [laminar.sh](https://laminar.sh/) |
| Weave (W&B) | not found | [wandb.ai/site/weave](https://wandb.ai/site/weave/) |
| MLflow | "30 Million+" "Package Downloads / Month". "900+ contributors". "20K+ GitHub stars". All of MLflow, not tracing alone. | [mlflow.org](https://mlflow.org/) |
| *eval:* Promptfoo | "156 of the Fortune 500 use Promptfoo in their AI development lifecycle". "300,000+ developers". | [promptfoo.dev](https://www.promptfoo.dev/) |
| *eval:* DeepEval | Usage numbers: not found. Only case-study names (Finom, RLDatix, Amdocs, Humach, Supernormal). | [confident-ai.com](https://www.confident-ai.com/) |
| *eval:* Ragas | not found | [ragas.io](https://www.ragas.io/) |
| *eval:* Inspect AI | "developed by the UK AI Security Institute and Meridian Labs". "over 200 pre-built evaluations". Who uses it: not found. | [inspect.aisi.org.uk](https://inspect.aisi.org.uk/) |

## 1.4 Money and ownership news that changes the picture

| product | news (one line) | link |
|---|---|---|
| Langfuse | 2026-01-16: "ClickHouse has acquired Langfuse." Also: "Langfuse stays open source and self‑hostable. There are no planned changes to licensing." | [langfuse.com/blog/joining-clickhouse](https://langfuse.com/blog/joining-clickhouse) |
| LangSmith | 2026-11-13: "LangChain raised $300M at a $3B valuation", led by CapitalG. | [langchain.com/blog/series-c](https://www.langchain.com/blog/series-c) |
| Braintrust | 2026-02-17: "$80M" Series B "led by ICONIQ". Valuation is not on Braintrust's page (Axios reports $800M; I did not open that page). 2026-05-06: TechCrunch reports "unauthorized access" to a Braintrust AWS account that held customers' AI provider keys; all customers were told to rotate keys. | [braintrust.dev/blog/announcing-series-b](https://www.braintrust.dev/blog/announcing-series-b), [axios.com](https://www.axios.com/pro/enterprise-software-deals/2026/02/17/ai-observability-braintrust-80-million-800-million), [techcrunch.com](https://techcrunch.com/2026/05/06/ai-evaluation-startup-braintrust-confirms-breach-tells-every-customer-to-rotate-sensitive-keys/) |
| Datadog | not found (nothing that changes the picture) | |
| Arize Phoenix | 2025-02-20: Arize raised a $70M Series C (from a search result; page not opened). | [arize.com/blog/arize-ai-raises-70m-series-c](https://arize.com/blog/arize-ai-raises-70m-series-c/) |
| Opik (Comet) | not found | |
| Helicone | 2026-03-03: bought by Mintlify. "Helicone will continue operating in maintenance mode—security updates, bug fixes, and new models will keep shipping. We'll work closely with every customer to support a smooth migration to another platform." | [mintlify.com/blog/mintlify-acquires-helicone](https://www.mintlify.com/blog/mintlify-acquires-helicone) |
| Laminar | Y Combinator company. Amount raised: not found. 2026-10-19: launched a model that finds errors in traces. | [news.ycombinator.com/item?id=50154029](https://news.ycombinator.com/item?id=50154029) |
| Weave (W&B) | 2025-05-05: CoreWeave completed the purchase of Weights & Biases (from a search result; the press pages returned 404 and 403 to me). | [coreweave.com/blog/coreweave-completes-acquisition-of-weights-biases](https://coreweave.com/blog/coreweave-completes-acquisition-of-weights-biases) |
| MLflow | not found (it stays a Databricks-led open project) | |
| *eval:* Promptfoo | 2026-03-09: OpenAI said it will buy Promptfoo. "we will continue building the open-source project". If the deal closed: not found. | [openai.com/index/openai-to-acquire-promptfoo](https://openai.com/index/openai-to-acquire-promptfoo/) |
| *eval:* DeepEval, Ragas, Inspect AI | not found | |

Count from this table: **5 of the 10 products** had a big change. 3 changed owner in 2025 or 2026 (Langfuse, Helicone, Weave through W&B). 2 had a large round in 2026 (LangSmith, Braintrust).

## 1.5 Ranking by usage, and how sure it is

No source gives real users or stored traces for all products. This ranking uses downloads, stars and vendor claims together. It is my reading of the evidence above.

| rank | product | main evidence | how sure |
|---|---|---|---|
| 1 or 2 | LangSmith | most SDK downloads by far (94.6 M per month), but the number is pulled up by LangChain; "More than 7,000 organizations" (vendor) | medium: surely top 3, exact place not known |
| 1 or 2 | Langfuse | 31.2 M PyPI per month and 4.8 M npm per week with no known inflation; 37,973 stars, most of the open products; "50,000+ companies" (vendor) | high that it is first among open-source products |
| 3 | MLflow (tracing part) | 18.8 M per month for `mlflow-tracing`, but `mlflow` installs it by default | low: tracing share is not public |
| cannot rank | Datadog LLM Observability | no public number for the LLM product | none |
| 4 | Braintrust | 8.1 M PyPI per month, 2.0 M npm per week; closed product | medium |
| 5 | Arize Phoenix | 12,478 stars; `arize-phoenix-otel` 2.0 M per month; server package 0.56 M per month | medium |
| 6 | Opik (Comet) | 23,527 stars, 2.6 M PyPI per month, 50 K npm per week | medium. Stars put it above Phoenix; downloads put it near Phoenix. The order of 5 and 6 is not sure. |
| 7 | Laminar | 4.5 M PyPI per month (cause not found), 3,533 stars, 35 contributors | low: the download number does not fit the other signs |
| 8 | Weave (W&B) | 0.73 M PyPI per month, 0.21 M npm per week | medium |
| 9 | Helicone | 6,297 stars; proxy use is not in any download number; in maintenance mode since 2026-03 | low on the size, high that it is not growing |

Eval tools, same method: Promptfoo first (27,806 stars, 1.05 M npm per week, "300,000+ developers" vendor claim), then DeepEval (19,731 stars, 3.3 M PyPI per month), then Inspect AI (3.5 M PyPI per month, 3,365 stars) and Ragas (16,469 stars, 1.2 M PyPI per month). The order of the last two is not sure: downloads and stars disagree.

**Overall: the top two (LangSmith, Langfuse) and the bottom two (Weave, Helicone) are fairly sure. The middle is not.** Places 3 to 7 can move by one or two with better data. Datadog cannot be placed at all.

---

# HALF 2: what users complain about (storage, query, running the product)

## 2.0 Summary of counts

97 sources in 8 themes. Each source is in one theme.

| theme | sources | Langfuse | LangSmith | Opik | Phoenix | MLflow | Helicone | Laminar | Weave | Braintrust | Datadog |
|---|---|---|---|---|---|---|---|---|---|---|---|
| 1. slow or limited search, filters, dashboards | 21 | 9 | 3 | 5 | 3 | 0 | 1 | 0 | 0 | 0 | 0 |
| 2. large traces and big payloads | 13 | 3 | 4 | 2 | 0 | 2 | 0 | 0 | 1 | 1 | 0 |
| 3. self-hosting is heavy | 23 | 14 | 0 | 1 | 0 | 2 | 3 | 3 | 0 | 0 | 0 |
| 4. cost of hosted plans | 4 | 0 | 3 | 0 | 0 | 0 | 0 | 0 | 1 | 0 | 0 |
| 5. lost or late data, rate limits | 13 | 3 | 3 | 1 | 4 | 0 | 0 | 1 | 0 | 1 | 0 |
| 6. deletes and retention | 7 | 1 | 2 | 1 | 1 | 1 | 0 | 1 | 0 | 0 | 0 |
| 7. export and lock-in | 6 | 2 | 1 | 1 | 1 | 0 | 1 | 0 | 0 | 0 | 0 |
| 8. evals data and trace totals hard to query | 10 | 4 | 2 | 1 | 1 | 2 | 0 | 0 | 0 | 0 | 0 |
| **total** | **97** | **36** | **18** | **12** | **10** | **7** | **5** | **5** | **2** | **2** | **0** |

Strong themes: 1, 2, 3, 5. Middle: 8, 6, 7. **Weak: 4 (cost), with only 4 first-hand sources.**

## Theme 1. Slow or limited text search; filters that time out; slow dashboards (21 sources)

All 21: Langfuse [#10107](https://github.com/langfuse/langfuse/issues/10107), [#10334](https://github.com/langfuse/langfuse/issues/10334), [#19002](https://github.com/orgs/langfuse/discussions/19002), [#11317](https://github.com/langfuse/langfuse/issues/11317), [#11538](https://github.com/langfuse/langfuse/issues/11538), [#17824](https://github.com/langfuse/langfuse/issues/17824), [#13658](https://github.com/langfuse/langfuse/issues/13658), [#15750](https://github.com/langfuse/langfuse/issues/15750) †, [#15072](https://github.com/langfuse/langfuse/issues/15072); Phoenix [#8420](https://github.com/Arize-ai/phoenix/issues/8420) †, [#6201](https://github.com/Arize-ai/phoenix/issues/6201) †, [#10699](https://github.com/Arize-ai/phoenix/issues/10699); Opik [#1472](https://github.com/comet-ml/opik/issues/1472), [#7298](https://github.com/comet-ml/opik/issues/7298), [#8936](https://github.com/comet-ml/opik/issues/8936) †, [#1624](https://github.com/comet-ml/opik/issues/1624), [#3448](https://github.com/comet-ml/opik/issues/3448); LangSmith forum [3109](https://forum.langchain.com/t/filtering-on-metadata-and-on-output-key-both-are-not-working/3109), [3684](https://forum.langchain.com/t/question-about-langsmith-trace-search/3684), [1482](https://forum.langchain.com/t/langsmith-is-down/1482); Helicone [#4908](https://github.com/Helicone/helicone/issues/4908).

Best ones:

| product | date | quote | fixed? |
|---|---|---|---|
| Langfuse (self-hosted v4.24.0) | 2026-10-19 | "We have a prod project with ~63M observations (~29M/month). Hitting the hardcoded ~35s dashboard query timeout for anything beyond ~30-day windows." They tried 16 vCPU / 32 Gi with 3 replicas. [#19002](https://github.com/orgs/langfuse/discussions/19002) | No answer in the thread. |
| Langfuse (self-hosted v3) | 2025-11-10 | "Backend Service Overloaded - Database resource limit exceeded. Please use more specific filters or shorter time range." Maintainer, 2026-03-17: "We are aware of the issue and recommend to upgrade large instances to >=128gb memory." [#10334](https://github.com/langfuse/langfuse/issues/10334) | Vendor says the v4 data model fixes it ([docs/v4](https://langfuse.com/docs/v4)). The 2026-10 report above is on v4. |
| Langfuse (text search) | 2026-01-14 | Full-text search "fails to return results for non-English text (Arabic, Chinese, Japanese, etc.), even when the traces contain exact matches." [#11538](https://github.com/langfuse/langfuse/issues/11538) | Fixed: [PR #13644](https://github.com/langfuse/langfuse/pull/13644) merged, closed 2026-05-29. |
| Langfuse v4 (text search) | 2026-09-23 | Thai has no spaces between words: "searching for an individual Thai word contained in that sentence returns no results." [#17824](https://github.com/langfuse/langfuse/issues/17824) | Open. [PR #17918](https://github.com/langfuse/langfuse/pull/17918) not merged. |
| Phoenix (self-hosted, Postgres) | 2025-07-04 | About 44 GB of data: "as the data piled up, browsing through traces and spans became slower and slower, eventually rendering the UI nearly unusable." [#8420](https://github.com/Arize-ai/phoenix/issues/8420) | Fixed: [PR #8539](https://github.com/Arize-ai/phoenix/pull/8539) merged. A later report of the same kind is still open: [#10699](https://github.com/Arize-ai/phoenix/issues/10699) (2025-12-18). |
| Opik (self-hosted) | 2026-07-01 | "MetricsTab trace existence probe omits time range and causes full project scan". [#7298](https://github.com/comet-ml/opik/issues/7298) | Fixed: [PR #7378](https://github.com/comet-ml/opik/pull/7378) merged. The same class came back in [#8936](https://github.com/comet-ml/opik/issues/8936) (2026-10-14, fixed by [PR #8937](https://github.com/comet-ml/opik/pull/8937)). |
| LangSmith | 2026-03-09 | Filter by a metadata key that is on the trace: "when I search by this metadata key it finds zero traces or runs." [forum 3109](https://forum.langchain.com/t/filtering-on-metadata-and-on-output-key-both-are-not-working/3109) | No fix named in the thread (6 posts). |

Also in this theme: Langfuse's own scaling page says slow pages are "usually related to insufficient resources on the ClickHouse database or missing time filters" ([langfuse.com/self-hosting/configuration/scaling](https://langfuse.com/self-hosting/configuration/scaling)). In the v4 announcement thread a user wrote (2026-03-31): "V3 reads all raw data, so query speed slows down significantly as the number of rows in a table increases" ([comment](https://github.com/langfuse/langfuse/discussions/12518#discussioncomment-16387690); thread counted in theme 3).

## Theme 2. Large traces or big payloads that fail, are cut, or slow the UI (13 sources)

All 13: Langfuse [#4940](https://github.com/langfuse/langfuse/issues/4940) †, [#10935](https://github.com/langfuse/langfuse/issues/10935), [#19558](https://github.com/orgs/langfuse/discussions/19558); Opik [#4136](https://github.com/comet-ml/opik/issues/4136), [#1905](https://github.com/comet-ml/opik/issues/1905); LangSmith forum [217](https://forum.langchain.com/t/logging-experiments-doesnt-work-due-to-size-exceeded/217), [2717](https://forum.langchain.com/t/eu-langsmith-tracing-runs-dropped-over-20mb-missing-image-previews-after-attachment-chunking/2717), [2445](https://forum.langchain.com/t/best-way-to-handle-very-large-tool-outputs-in-langgraph-avoid-llm-langsmith-overload/2445), SDK [#3415](https://github.com/langchain-ai/langsmith-sdk/issues/3415); MLflow [#24314](https://github.com/mlflow/mlflow/issues/24314) †, [#27044](https://github.com/mlflow/mlflow/issues/27044) †; Weave [#4119](https://github.com/wandb/weave/issues/4119); Braintrust SDK [#2353](https://github.com/braintrustdata/braintrust-sdk-javascript/issues/2353).

Best ones:

| product | date | quote | fixed? |
|---|---|---|---|
| MLflow (SQL store) | 2026-07-07 | "For a trace with 32,843 spans, this causes the trace UI to hang/crash and can also cause API requests to time out." The payload was "~81.8 MB". [#24314](https://github.com/mlflow/mlflow/issues/24314) | Open. [PR #25166](https://github.com/mlflow/mlflow/pull/25166) not merged. |
| Opik (self-hosted) | 2025-11-19 | About 3,000 spans in one trace: "the backend container often crashes just handeling 3K and the load time when running it locally is around 20-25 seconds". ClickHouse error: "memory limit exceeded: would use 6.89 GiB". [#4136](https://github.com/comet-ml/opik/issues/4136) | Closed with no code fix. The maintainer said this is expected with 6 GB of memory. |
| LangSmith (EU cloud) | 2026-01-12 | Runs do not show up: "The content length of 29568864 bytes exceeds the maximum". Reply: "25MB is a hard limit. You can still trace images above that limit by using attachments. The only caveat being that attachments are not indexed/searchable". [forum 2717](https://forum.langchain.com/t/eu-langsmith-tracing-runs-dropped-over-20mb-missing-image-previews-after-attachment-chunking/2717) | A limit, not a bug. **Docs unclear:** the thread title and an older reply ([forum 217](https://forum.langchain.com/t/logging-experiments-doesnt-work-due-to-size-exceeded/217)) say 20 MB per request; this reply says 25 MB. |
| Langfuse | 2025-01-08 | "most of our production flows are being truncated due to exceeding this limit" (1 MB). [#4940](https://github.com/langfuse/langfuse/issues/4940) | Fixed 2025-02-05: the SDKs got `LANGFUSE_MAX_EVENT_SIZE_BYTES` and `LANGFUSE_MAX_BATCH_SIZE_BYTES` (maintainer reply in the issue). |
| Langfuse (self-hosted v3 to v4) | 2026-11-02 | The data move to v4 "fails with `RangeError: Invalid string length`" on one large trace, "even with batchSize=1". [#19558](https://github.com/orgs/langfuse/discussions/19558) | Fix announced: [PR #20131](https://github.com/langfuse/langfuse/pull/20131). |
| Weave | 2025-04-11 | Logged bytes: "the actual data is also truncated when exported". [#4119](https://github.com/wandb/weave/issues/4119) | Open. |

Pattern in 3 of the 13 (LangSmith [#3415](https://github.com/langchain-ai/langsmith-sdk/issues/3415), Braintrust [#2353](https://github.com/braintrustdata/braintrust-sdk-javascript/issues/2353), Langfuse [#10935](https://github.com/langfuse/langfuse/issues/10935)): an agent sends the whole chat so far on every turn, so the stored text grows with the square of the number of turns. Both SDK issues were fixed on the client side ([PR #3425](https://github.com/langchain-ai/langsmith-sdk/pull/3425); Braintrust release 3.28.0, named in the issue).

## Theme 3. Self-hosting is heavy: many services, memory, ClickHouse work, upgrades (23 sources)

All 23: Langfuse issues [#6572](https://github.com/langfuse/langfuse/issues/6572), [#9368](https://github.com/langfuse/langfuse/issues/9368) †, [#7591](https://github.com/langfuse/langfuse/issues/7591), [#12172](https://github.com/langfuse/langfuse/issues/12172), [#20494](https://github.com/langfuse/langfuse/issues/20494), [#6765](https://github.com/langfuse/langfuse/issues/6765), [#6198](https://github.com/langfuse/langfuse/issues/6198), [#11603](https://github.com/langfuse/langfuse/issues/11603); Langfuse discussions [#19378](https://github.com/orgs/langfuse/discussions/19378), [#19059](https://github.com/orgs/langfuse/discussions/19059), [#19984](https://github.com/orgs/langfuse/discussions/19984), [#12518](https://github.com/orgs/langfuse/discussions/12518); Hacker News [46589665](https://news.ycombinator.com/item?id=46589665), [46656836](https://news.ycombinator.com/item?id=46656836) (both about Langfuse); Laminar [#2176](https://github.com/lmnr-ai/lmnr/issues/2176), [#832](https://github.com/lmnr-ai/lmnr/issues/832), [#2309](https://github.com/lmnr-ai/lmnr/issues/2309); Opik [#2676](https://github.com/comet-ml/opik/issues/2676); Helicone [#5657](https://github.com/Helicone/helicone/issues/5657), [#4695](https://github.com/Helicone/helicone/issues/4695), [#3549](https://github.com/Helicone/helicone/issues/3549); MLflow [#26709](https://github.com/mlflow/mlflow/issues/26709) †, [#27691](https://github.com/mlflow/mlflow/issues/27691).

Doc fact first. Langfuse's scaling page lists 6 parts with these smallest sizes: web "2 CPU, 4 GiB", worker "2 CPU, 4 GiB", PostgreSQL "2 CPU, 4 GiB", Redis/Valkey "1 CPU, 1.5 GiB", ClickHouse "2 CPU, 8 GiB", and blob storage. That is 21.5 GiB before blob storage (my sum). "In general, we recommend at least 16 GiB of memory for larger deployments" for ClickHouse. ([langfuse.com/self-hosting/configuration/scaling](https://langfuse.com/self-hosting/configuration/scaling))

Best ones:

| product | date | quote | fixed? |
|---|---|---|---|
| Langfuse v3 | 2025-04-23 | "Since upgrading to V3, it seems Clickhouse consumes a lot of CPU frequently even if there's no usage of Langfuse." "Is there any solution for a more lightweight approach for local dev?" Maintainer, 2025-06-25: "there are currently no plans to create a lightweight mode for Langfuse that relies only on Postgres." [#6572](https://github.com/langfuse/langfuse/issues/6572) | Not fixed. Closed as answered. |
| Laminar (self-hosted) | 2026-08-01 | After one month of light use: ClickHouse's own log tables "13.4 GiB", all Laminar data "15.6 KiB", ClickHouse CPU "~330 %". [#2176](https://github.com/lmnr-ai/lmnr/issues/2176) | [PR #2190](https://github.com/lmnr-ai/lmnr/pull/2190) merged; the issue is still open. Langfuse documents the same trap: these tables have "no TTL" by default ([FAQ](https://langfuse.com/faq/all/reduce-clickhouse-disk-size)). |
| Langfuse (v3 to v4) | 2026-10-20 | The data move ran in the wrong mode, so "the last ~13 days exist only in the old tables". [#19059](https://github.com/orgs/langfuse/discussions/19059). Also "migration stuck at Active status" ([#19378](https://github.com/orgs/langfuse/discussions/19378), 2026-10-26). | #19059 has no answer. #19378 is answered. |
| Langfuse (v2 to v3) | 2026-01-17 | "the painful migration to Clickhouse from v2 to v3". [HN 46656836](https://news.ycombinator.com/item?id=46656836). And: "The only thing that exceeds that in our whole stack is the Clickhouse shard, which comes with Langfuse." [HN 46589665](https://news.ycombinator.com/item?id=46589665) (2026-01-12, about memory use) | Opinions, nothing to fix. |
| Langfuse (v4 for self-hosters) | 2026-03-16 to 2026-06-23 | Cloud got the new data model first. "Any ETA on when it will be available for self-hosting?" (14 upvotes). "Do you have updates on the release date?" (16 upvotes, 2026-04-23). [#12518](https://github.com/orgs/langfuse/discussions/12518) | Resolved later: an upgrade guide from v3 to v4 exists ([guide](https://langfuse.com/self-hosting/upgrade/upgrade-guides/upgrade-v3-to-v4)); the first date of the self-hosted v4 release was not read. |
| MLflow | 2026-11-11 | The upgrade to 3.18.0 "took about 60-82 minutes (about 1.02M traces, 2.36M spans, 60k assessments; 19 GB database" with the server off, and no progress output. [#27691](https://github.com/mlflow/mlflow/issues/27691). Before the fix it did "not finish when `spans` is large" ([#26709](https://github.com/mlflow/mlflow/issues/26709)). | #26709 fixed by [PR #26710](https://github.com/mlflow/mlflow/pull/26710). #27691 closed 2026-11-12; fix not read. |

Helicone: 3 self-hosting reports (the Docker image does not start, or sends the user to the hosted site). Two were closed as "not planned" ([#4695](https://github.com/Helicone/helicone/issues/4695) on 2025-10-06, [#5657](https://github.com/Helicone/helicone/issues/5657) on 2026-11-13); the third is open.

## Theme 4. Cost of the hosted plans (4 sources; weak)

All 4: LangSmith forum [795](https://forum.langchain.com/t/not-able-to-delete-not-used-extended-data-retention-traces/795), SDK [#2425](https://github.com/langchain-ai/langsmith-sdk/issues/2425), Hacker News [46398376](https://news.ycombinator.com/item?id=46398376); Weave [#4391](https://github.com/wandb/weave/issues/4391).

**This theme is thin.** I found many price-comparison pages, but they are written by vendors or their rivals, so they are not counted. First-hand user reports: 4, and 3 are about one product.

| product | date | quote | fixed? |
|---|---|---|---|
| LangSmith | 2025-07-29 | A user runs evals and wants only the scores. Reply: "All traces with feedback on them automatically get converted into Extended Data Retention traces." And: "Deleting traces doesn't affect your usage limits or billing." [forum 795](https://forum.langchain.com/t/not-able-to-delete-not-used-extended-data-retention-traces/795) | By design. |
| LangSmith | 2026-02-13 | "The usage default shows 14 days, but every new project that is created comes with 400 day retention how to fix this?" [SDK #2425](https://github.com/langchain-ai/langsmith-sdk/issues/2425) | Closed the same day; the answer was not read. |
| Weave | 2025-05-02 | "my account is clearly counting uploading datasets to my ingestion usage" (800 MB of datasets, about 2 MB of traces). [#4391](https://github.com/wandb/weave/issues/4391) | Open. |
| LangSmith | 2025-12-27 | The prompt workflow "gets quite expensive quite fast". [HN 46398376](https://news.ycombinator.com/item?id=46398376) | Opinion. |

One doc fact that belongs here: on self-hosted Langfuse, the data retention feature needs the paid edition ("Self Hosted | Enterprise Edition", [docs](https://langfuse.com/docs/administration/data-retention)). Without it the user sets ClickHouse rules by hand (see theme 6).

Not found: first-hand cost complaints about Langfuse Cloud, Braintrust, Datadog, Opik, Phoenix, Laminar.

## Theme 5. Lost or late data; ingestion delays; rate limits (13 sources)

All 13: Langfuse [#6380](https://github.com/langfuse/langfuse/issues/6380), [#19875](https://github.com/orgs/langfuse/discussions/19875), Hacker News [50270795](https://news.ycombinator.com/item?id=50270795); Phoenix [#17380](https://github.com/Arize-ai/phoenix/issues/17380) †, [#10021](https://github.com/Arize-ai/phoenix/issues/10021), [#16113](https://github.com/Arize-ai/phoenix/issues/16113) †, [#17381](https://github.com/Arize-ai/phoenix/issues/17381) †; Opik [#8646](https://github.com/comet-ml/opik/issues/8646); LangSmith SDK [#1800](https://github.com/langchain-ai/langsmith-sdk/issues/1800), [#1769](https://github.com/langchain-ai/langsmith-sdk/issues/1769), forum [3026](https://forum.langchain.com/t/bulk-exporting-trace-data-delays/3026); Laminar [#797](https://github.com/lmnr-ai/lmnr/issues/797); Braintrust SDK [#1414](https://github.com/braintrustdata/braintrust-sdk-javascript/issues/1414).

Best ones:

| product | date | quote | fixed? |
|---|---|---|---|
| Phoenix (Postgres; written from Phoenix Cloud's own logs) | 2026-10-29 | "A client exports spans, gets a successful response, and some of those spans never show up in the project." 184 spans were dropped in the window. [#17380](https://github.com/Arize-ai/phoenix/issues/17380) | Fixed: PRs [#17386](https://github.com/Arize-ai/phoenix/pull/17386) and [#17438](https://github.com/Arize-ai/phoenix/pull/17438) merged. |
| Langfuse (self-hosted) | 2025-04-08 | "Trace ingestion fails during ClickHouse downtime and data is not recovered after restart". Maintainer: "we stop all retries after a certain number of failures." [#6380](https://github.com/langfuse/langfuse/issues/6380) | By design. The user must watch a dead-letter queue and replay it. |
| Opik (self-hosted) | 2026-09-30 | Redis connections go stale "roughly every 2-5 days in our environment", "breaking trace ingestion". [#8646](https://github.com/comet-ml/opik/issues/8646) | Fixed: [PR #8755](https://github.com/comet-ml/opik/pull/8755) merged. |
| LangSmith | 2025-06-16 | "POST request to /runs returns 202 but traces are not created". [SDK #1800](https://github.com/langchain-ai/langsmith-sdk/issues/1800) | Closed 2025-06-18; cause not read. |
| LangSmith | 2026-02-25 | "There has been several hour of delay on bulk exports from langsmith." Reply: there is no public SLO for bulk exports. [forum 3026](https://forum.langchain.com/t/bulk-exporting-trace-data-delays/3026) | Not a fix; a backlog. |
| Langfuse | 2026-10-28 | "few minute gap before code execution and traces being available". A reply says: "The delay in Langfuse only happens if you are ingesting via outdated SDKs/endpoints." [HN 50270795](https://news.ycombinator.com/item?id=50270795), [reply](https://news.ycombinator.com/item?id=50274564) | Vendor-side claim: fixed with the new SDKs. Langfuse's own number (FINDINGS F22, second-hand): 90% of updates within 10 s. |

Rate limits: I found no strong public complaint about ingestion rate limits. Phoenix [#10021](https://github.com/Arize-ai/phoenix/issues/10021) (`RESOURCE_EXHAUSTED`, open since 2025-10-27) is back-pressure from a full in-memory queue, by the maintainer's reply.

## Theme 6. Deletes and retention that are slow or missing; privacy requests (7 sources)

All 7: LangSmith forum [199](https://forum.langchain.com/t/how-to-delete-traces-or-runs/199), forum [3820](https://forum.langchain.com/t/is-there-a-limit-on-runs-deleted-by-api-v1-runs-delete-when-using-filtered-metadata/3820) with [3849](https://forum.langchain.com/t/how-can-i-verify-my-runs-have-been-queued-for-deletion-via-the-api/3849) (one user, counted once); Langfuse [#18748](https://github.com/orgs/langfuse/discussions/18748); Opik [#7570](https://github.com/comet-ml/opik/issues/7570); Phoenix [#17561](https://github.com/Arize-ai/phoenix/issues/17561) †; Laminar [#1179](https://github.com/lmnr-ai/lmnr/issues/1179); MLflow [#24895](https://github.com/mlflow/mlflow/issues/24895) †.

| product | date | quote | fixed? |
|---|---|---|---|
| LangSmith (a privacy pipeline) | 2026-06-02 | "We are trying to develop a pipeline for removing traces for complian[ce]". Replies: the API "enforces the same 1000-traces-per-request limit"; "LangSmith runs the delete job on the weekend"; "There is no confirmation callback or completion payload". After a week the runs were still visible. [forum 3849](https://forum.langchain.com/t/how-can-i-verify-my-runs-have-been-queued-for-deletion-via-the-api/3849), [forum 3820](https://forum.langchain.com/t/is-there-a-limit-on-runs-deleted-by-api-v1-runs-delete-when-using-filtered-metadata/3820) | By design. |
| LangSmith | 2025-07-02 | "When a user deletes their account I want to delete all the user data on langsmith." First reply: delete runs one by one. [forum 199](https://forum.langchain.com/t/how-to-delete-traces-or-runs/199) | A batch delete endpoint exists (third post in the thread). |
| Phoenix (written from Phoenix Cloud's own logs) | 2026-11-03 | "Clear project" on a nearly full database: "PostgreSQL ran out of disk writing WAL in the middle of the delete, and PostgreSQL then went down." Down for about 4 hours. [#17561](https://github.com/Arize-ai/phoenix/issues/17561) | Open. Two PRs not merged. |
| Opik (self-hosted) | 2026-07-22 | "just want to keep last 7 days of traces". Answer: set a ClickHouse TTL by hand on `traces`, `spans` and four more tables, plus a storage rule for attachments. [#7570](https://github.com/comet-ml/opik/issues/7570) | Answered; no built-in setting named. |
| Laminar (self-hosted) | 2026-02-03 | "trace entries cannot be downloaded or deleted using both the Python web interface and the Python SDK." [#1179](https://github.com/lmnr-ai/lmnr/issues/1179) | Open. |

See also Langfuse [#10935](https://github.com/langfuse/langfuse/issues/10935) (theme 2): "Thousands of spans are placed under a single trace and this super long trace cannot be deleted anymore." Langfuse's scaling page has a section named "Slow or timing-out deletions" ([link](https://langfuse.com/self-hosting/configuration/scaling)).

## Theme 7. Export and lock-in (6 sources)

All 6: Langfuse [#20327](https://github.com/orgs/langfuse/discussions/20327), [#9856](https://github.com/orgs/langfuse/discussions/9856) †; Phoenix [#10746](https://github.com/Arize-ai/phoenix/issues/10746); LangSmith forum [2402](https://forum.langchain.com/t/error-when-trying-to-create-a-destination-for-bulk-export/2402); Opik [#5494](https://github.com/comet-ml/opik/issues/5494); Helicone, Hacker News [47239539](https://news.ycombinator.com/item?id=47239539).

| product | date | quote | fixed? |
|---|---|---|---|
| Langfuse (self-hosted v3) | 2026-11-16 | "The trace-export path currently hard-codes `request_timeout: 180_000`. For large exports, this results in ClickHouse terminating the query after approximately 185 seconds". [#20327](https://github.com/orgs/langfuse/discussions/20327) | Open request. |
| Langfuse | 2026-10-19 | Getting data out by API: "~100 obs/sec throughput means 28+ hours to pull 29M rows — not viable for ad-hoc analysis". [#19002](https://github.com/orgs/langfuse/discussions/19002) (counted in theme 1) | No answer. |
| Helicone | 2026-03-03 | A reader quotes the sale notice, "services will remain live for the foreseeable future in maintenance mode", and adds: "Hmm". [HN 47239539](https://news.ycombinator.com/item?id=47239539). Mintlify: "We'll work closely with every customer to support a smooth migration to another platform." ([post](https://www.mintlify.com/blog/mintlify-acquires-helicone)) | The product is not going on. Users must move. |
| Opik | 2026-03-03 | "Missing traces when importing into new workspace" (after `opik export`). [#5494](https://github.com/comet-ml/opik/issues/5494) | Closed 2026-09-28; fix not read. |
| Phoenix | 2025-12-25 | "there's no easy way to copy or export a trace (or selected spans) directly from the UI." [#10746](https://github.com/Arize-ai/phoenix/issues/10746) | Open. |

One user view on lock-in (2026-10-28): "If you only want observability then it is save and easy to switch to/from LangFuse. Other features (if you care about) are more lock-in." ([HN 50270795](https://news.ycombinator.com/item?id=50270795), counted in theme 5). This theme is middle strength: 6 sources, and only the first three are strong.

## Theme 8. Evals data and trace totals that are hard to query or compare (10 sources)

All 10: Langfuse [#12691](https://github.com/orgs/langfuse/discussions/12691) †, [#10971](https://github.com/orgs/langfuse/discussions/10971), [#11138](https://github.com/langfuse/langfuse/issues/11138), [#16077](https://github.com/langfuse/langfuse/issues/16077); Opik [#7856](https://github.com/comet-ml/opik/issues/7856); LangSmith SDK [#1578](https://github.com/langchain-ai/langsmith-sdk/issues/1578), forum [4396](https://forum.langchain.com/t/why-can-you-now-only-bulk-add-max-100-traces-to-annotation-queues-is-there-a-workaround/4396); MLflow [#25963](https://github.com/mlflow/mlflow/issues/25963), [#26524](https://github.com/mlflow/mlflow/issues/26524); Phoenix [#6052](https://github.com/Arize-ai/phoenix/issues/6052).

| product | date | quote | fixed? |
|---|---|---|---|
| Langfuse v4 | 2026-08-13 | In the new table "there is no way to see the aggregated total cost of a trace at the row level." 25 comments, 13 reactions. [#16077](https://github.com/langfuse/langfuse/issues/16077) | Open. [PR #20987](https://github.com/langfuse/langfuse/pull/20987) not merged. |
| Langfuse | 2025-12-08 | "we are struggling to answer more complex questions that require joining data." [#10971](https://github.com/orgs/langfuse/discussions/10971). Same ask, 2026-03-20: "more complex analyses often require combining multiple API calls across sessions, traces, and observations." [#12691](https://github.com/orgs/langfuse/discussions/12691) | Open ideas. |
| Langfuse (self-hosted, many evals) | 2025-12-15 | The check "does an eval job for this trace + evaluator already exist?" runs on a table with "millions of rows" and "keeps Postgres CPU at 100%". [#11138](https://github.com/langfuse/langfuse/issues/11138) | Closed 2026-03-24; fix not read. |
| LangSmith | 2025-03-15 | With 100k to 150k dataset examples, "later batches become painfully slow (minutes to hours)". [SDK #1578](https://github.com/langchain-ai/langsmith-sdk/issues/1578) | Open. |
| Opik (self-hosted) | 2026-08-15 | "Experiments page hangs indefinitely after bulk project-migration (8,000+ experiments)". [#7856](https://github.com/comet-ml/opik/issues/7856) | Open. |
| MLflow | 2026-09-18 | The run's table "only discovers assessment columns present in the first 100 traces." [#25963](https://github.com/mlflow/mlflow/issues/25963) | Open. |

## Other complaints (not about the store; at most 5 lines)

- Wrong or missing cost and token numbers for new models: many issues in Langfuse, Helicone, Weave, Opik (example: [Helicone #5690](https://github.com/Helicone/helicone/issues/5690)).
- SDK breaks after language or framework upgrades (Python 3.14, Pydantic, Vercel AI SDK): example [Langfuse #9618](https://github.com/langfuse/langfuse/issues/9618), 50 reactions.
- Docs that are hard to follow: "maybe clickhouse can finally make sense of the langfuse documentation" ([HN 46656691](https://news.ycombinator.com/item?id=46656691)).
- Login and access rules for self-hosters (SSO, roles): example [Phoenix #10379](https://github.com/Arize-ai/phoenix/issues/10379).
- EU data rules after a US company buys the vendor: "Will be moving away immediately for this reason." ([HN 46659277](https://news.ycombinator.com/item?id=46659277), about Langfuse and ClickHouse).

---

# Where a new open-source trace store could win

**This part is my reasoned view, not a finding.** Each line names its theme and evidence. I did not check what Magpie does today beyond PRODUCT.md sections 1 to 4.

1. **One small process to run** (theme 3, 23 sources). Langfuse needs 6 parts and says there are "no plans to create a lightweight mode". A store that runs in the app or as one server answers the most common complaint.
2. **Upgrades that do not need a long data move** (theme 3). Langfuse v2 to v3, v3 to v4, and MLflow 3.18 (60 to 82 minutes offline for 19 GB) all hurt self-hosters. A stable file format with a version number is a selling point.
3. **Very large traces as a normal case** (theme 2, 13 sources). 3,000 to 33,000 spans in one trace break servers and screens today. Page the spans of a trace, keep one summary row per trace, never load a whole trace to answer a list.
4. **No small size cap on one request, or a clear one** (theme 2). LangSmith drops runs above 20 to 25 MB and its attachments are not searchable. Worth a test in Magpie: one span of 30 MB, written and searched.
5. **Text search that is right for every language** (theme 1). Langfuse failed on Arabic, Chinese and Japanese (fixed) and still fails on Thai. Worth a check in Magpie: words in languages with no spaces, and substring search.
6. **Lists and dashboards that stay fast as rows grow** (theme 1, 21 sources). The 35 s timeout at 63 M rows and "upgrade to >=128gb memory" show the gap. Saved sums and trace summary rows are the answer; publish numbers at that size.
7. **A clear promise at write time** (theme 5, 13 sources). Products answer "OK" and then drop spans, or stop retrying. The win is: accepted means stored, or an error the sender can retry.
8. **Deletes that are fast and can be checked, by user or tenant** (theme 6, 7 sources). LangSmith deletes on weekends, 1,000 per call, with no status. Opik and Laminar need hand-made ClickHouse rules. A delete call that returns a count, and a "keep N days" setting in the open version, would stand out.
9. **Export as plain files** (theme 7, 6 sources). 28 hours to pull 29 M rows by API and a 180 s export timeout are the pain. Data that is already open files on S3 can be copied with no export job. Helicone's end shows why users care.
10. **Scores, sessions and trace totals in the same query** (theme 8, 10 sources). Users ask for joins across sessions, traces, spans and scores, and for a trace's total cost in list rows. **Cost of hosted plans (theme 4) is not a proven win:** only 4 first-hand sources.

---

# What I could not find

- Reddit: nothing (the site refuses automated readers). The task named four subreddits; all are missing.
- Datadog LLM Observability: no public tracker, no first-hand complaint, no usage number for the LLM product.
- Braintrust: no public tracker for the platform. Only 2 weak SDK-side sources. Valuation is not on Braintrust's own page.
- First-hand complaints about hosted cost: only 4 (3 on LangSmith, 1 on Weave). Public blog posts by users about a surprise bill: none found; the search results were vendor and rival pages.
- Complaints about ingestion rate limits: none strong.
- Vendor usage numbers: Helicone, Weave, Opik, Laminar, DeepEval, Ragas (none stated on the pages read).
- Funding: Laminar amount, Comet (Opik), Confident AI (DeepEval). Why Ragas moved to the `vibrantlabsai` organization.
- Helicone's own sale post (HTTP 404 now). CoreWeave's press page (404 and 403); the date comes from a search result.
- Datadog page: the text was cut when read; only one quote is verified.
- MLflow: the share of use that is tracing.
- Langfuse discussions from 2025: the GitHub discussion search returned mostly 2026 threads, so 2025 coverage is partial.
- For several closed issues I did not read how they were fixed ("fix not read" in the tables).
