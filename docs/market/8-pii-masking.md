# Private-data masking at ingest

## Summary

- The products examined offer SDK callbacks, whole-field suppression, collector rules, or server-side scanning. The boundary differs by product. [L1] [DD1] [OT1]
- My reading: Datadog has the broadest documented rule and operations set here: built-in and custom rules, actions, scope, sample testing, and rule counts. Its cloud scanner still receives the original. [DD1] [DD2]
- Sentry is a useful default-on example, but its default rules do not promise to detect every kind of personal data. [S1]
- Users have reported incomplete coverage and surprising rule precedence or overlaps. These reports are not proof that every current release has the same bug. [OT2] [OT3] [L1]
- My recommendation: start with explicit field/path removal, configurable match replacement, and a small documented set of tested rules. Do not claim complete PII detection.
- Apply the policy before any durable log, index, preview, error report, or export. A read-time mask alone does not meet the requested storage guarantee.
- Make failures closed when the policy is required, and provide synthetic rule tests, counts, and clear per-tenant configuration.
- Measure scanning cost and detection quality on representative data before making performance or compliance claims.

All sources below were read on **2026-12-01**. Links in each section refer to the source list. “Not found” means not found in the public sources reviewed, not proof that a feature does not exist. “Default rules” means rules actually enabled by default, not merely examples or available libraries. Reversibility describes the documented action, not whether another system has retained a copy.

## 1. Products and placement

| Product | Where and configuration | Defaults, reversibility, and limits |
| --- | --- | --- |
| Langfuse | Python `mask_otel_spans` patches attributes at SDK export; legacy `mask` runs on SDK-created values. JS `LangfuseSpanProcessor` has a callback for input, output and metadata. Self-hosted Enterprise can call an HTTP masking service at server ingestion. [L1] [L2] | The examples are user callbacks, not documented built-in PII rules. Automatic masking by default: not found. Replacement is callback-defined. Server callback covers OTLP only, not legacy ingestion. Events reach blob storage before the asynchronous callback. Its default timeout is 500 ms and default failure mode is open; fail-closed drops events. Media handling precedes the Python export hook. [L1] [L2] |
| LangSmith | SDK `hide_inputs`/`hide_outputs` accept booleans or callbacks; `anonymizer` can use regex or a callback before upload. Environment switches hide whole inputs/outputs. There are separate read access controls. [LS1] [LS2] | PII regex examples are user supplied, not default rules. A built-in secret anonymizer preset exists; default activation for all SDK users: not found. It includes common secret patterns, with specifics and limits in its documentation. Reversibility depends on callback; read access controls retain the data. The secret documentation warns that traced Pydantic models bypass masking. [LS3] |
| Laminar (`lmnr`) | An optional CPU ONNX PII redactor runs in the server consumer during span processing. Helm enables it with `piiRedactor.enabled`. The redactor returns labeled byte ranges and canonical text; the server applies masks. [LM1] [LM2] | Service disabled by default. Exact model, entity coverage and default project mode: not found in the sources reviewed. Fixed replacement mode discards detected text in its output; a separate dual-mode design stores canonical original text and masks for read-time access control, so it is not equivalent to erasure. `content_masks` stores `(start, end, label)` byte ranges alongside deduplicated content in dual mode. The public design lists read paths that can bypass the policy. JSON-encoded text may be reserialized. [LM1] [LM2] [LM3] |
| Datadog LLM / Agent Observability and Sensitive Data Scanner | SDK span processors can change or drop spans before export. Cloud SDS scans at processing time before indexing; Observability Pipelines can scan logs inside the customer's environment. Scan groups and library or custom regex rules select targets and actions. [DD1] [DD2] [DD3] | Library includes email, card numbers, API keys, tokens and IP/network data; phone and names as enabled default Agent rules: not found. A managed Agent scanning group is created when its settings page is first accessed; whether active scanning and which rules are enabled by default: not found. Fixed replacement and hash are described as non-reversible; partial redaction leaves part visible. Reversible `mask` exists for some telemetry, but not Agent Observability. Sampled scanning cannot obfuscate. [DD1] [DD4] |
| Arize Phoenix / OpenInference | Instrumentation `TraceConfig` or `OPENINFERENCE_HIDE_*` variables suppress inputs, outputs, messages, text, images or vectors in the app. A custom span processor can apply regex or Presidio before export. Phoenix accepts OpenInference traces. [AR1] [AR2] | Documented hide flags default to false. They suppress whole categories; no default regex PII pack found. A removed value cannot be recovered from that output. Other instrumentations can still emit content; configure each producer. [AR1] [AR3] |
| Braintrust | Vendor describes a Python SDK masking function before transmission and custom logging middleware. [BT1] | Exact callback signature, default rules, default activation, reversibility and coverage: not found in the reviewed primary sources. The callback determines replacement. [BT1] |
| Helicone | `Helicone-Omit-Request` and `Helicone-Omit-Response` omit whole bodies from long-term logs. Python asynchronous logging can omit content before it is sent to the backend. Header mode still sends the bodies to the backend, which says they are held in memory. [H1] | Per-pattern PII redactor, default rule list and default enablement: not found. Omitted content is unavailable from the stored log; other copies are outside this claim. Omitting both bodies reduces debugging detail. [H1] |
| Mastra | `SensitiveDataFilter` is an SDK span output processor before export. It recursively walks input, output, attributes, metadata, errors, arrays and JSON-encoded strings. `sensitiveFields`, `redactionStyle`, and `redactionToken` configure it. [M1] | The default Observability config enables a 15-field name-based list including password, SSN and auth; replacement is `[REDACTED]`. The vendor example leaves email, phone and credit-card fields unchanged until added. This is not a free-text PII detector. Custom fields override the defaults, so include desired defaults explicitly. Full replacement is not reversible from the result; partial style exposes part. [M1] |
| OpenTelemetry Collector | Processors run between receivers and exporters. `redaction` uses allowed keys, blocked key patterns and blocked-value regexes, plus fixed replacement or hash/HMAC. `attributes` deletes or hashes named attributes; `transform` executes ordered OTTL statements. [OT1] [OT4] [OT5] | Rules must be configured and the processor put in a pipeline; no default email/phone/card/key/IP/name pattern pack found. Redaction defaults to an empty allowed-key list that fails closed for attributes unless `allow_all_keys` is set; default replacement is `****`. Default scanning is strings only. A fixed replacement is not reversible from output; HMAC preserves equality. An allow-value match bypasses blocking. [OT1] [OT2] |
| OpenLLMetry / Traceloop | SDK instrumentation has `TRACELOOP_TRACE_CONTENT=false`, JS `traceContent`, and per-workflow or context overrides. This suppresses capture at the app. [TL1] | Prompts, completions and embeddings are captured by default. A built-in PII replacement rule pack and default PII scrubbing: not found. Suppressed content cannot be recovered from those attributes; other instrumentation can still emit it. [TL1] |
| Grafana Tempo / Loki | Alloy `loki.process` provides `stage.replace` and `stage.luhn` before logs are sent to Loki; rules are configured by the operator. Tempo CLI can delete matching already stored traces, including a dry-run. [G1] [G2] | Automatic default PII pack and Tempo ingest-time PII scanner: not found. Fixed replacement discards the matched text in the forwarded output. Tempo deletion is remediation, not prevention. Alloy warns that even a Luhn-valid substring of a UUID can be falsely matched. [G1] [G2] |
| Sentry | SDK hooks can scrub locally. Server-side scrubbers run before saving; organization and project settings support field names, allowlisted fields, advanced selectors and regex rules. [S1] [S2] | Server scrubbing is enabled by default. Its documented defaults include card-like values and password, secret, API key, auth, credentials, private key, token and bearer strings. Default email, phone, IP and person-name detection: not found; IP scrubbing has a separate setting. Advanced rules can remove, mask or hash. Settings apply to new events; old stored data needs separate handling. [S1] [S2] [S3] |

**User reports and limits.** Collector users reported allowlist precedence that they found surprising and overlapping patterns producing different partial redactions; the latter issue is closed with a linked fix. Treat these as version-specific reports. Langfuse lists public requests for masking metadata, async masking and historical edits; the listing alone does not establish current status. Datadog documents that excluding an attribute can suppress the same match in a scanned attribute of the same event. [OT2] [OT3] [L1] [DD2]

## 2. OpenTelemetry GenAI content capture

OpenTelemetry's convention-writing guidance says sensitive or verbose attributes should be opt-in. The GenAI conventions are evolving; check the version and the actual instrumentation rather than assuming all emitters use the same switch or signal. The OpenTelemetry example sets `OTEL_INSTRUMENTATION_GENAI_CAPTURE_MESSAGE_CONTENT=true` to enable message content. The Java OpenAI instrumentation documents `otel.instrumentation.genai.capture-message-content` as false by default. [O1] [O2] [O3]

| Instrumentation | Documented content default / switch |
| --- | --- |
| OpenTelemetry Java agent OpenAI instrumentation | Message content false by default; enable its documented property. [O3] |
| OpenLLMetry | Prompts, completions and embeddings on by default; `TRACELOOP_TRACE_CONTENT=false` turns content off. [TL1] |
| OpenInference | The documented hide-input/output flags default to false. This does not establish defaults for every possible producer. [AR1] |
| OpenAI Agents SDK in Phoenix's example | `trace_include_sensitive_data` defaults true for that SDK; the example says other instrumentors remain independent. [AR3] |

## 3. Rule sets and detection quality

No single standard rule set was established by the sources. These are public starting points, with different scopes. Check the specific version and third-party/model licenses before reuse.

| Project | What it provides | License |
| --- | --- | --- |
| Gitleaks | Provider-specific secrets, regex, entropy, keywords and allowlists; designed for secret discovery. [R1] [R2] | MIT for the repository; separately check distribution and service terms. [R1] |
| TruffleHog | Credential detectors and optional verification; verification may contact providers and is unsuitable for an offline-only policy without disabling it. [R3] | AGPL-3.0 for v3. [R3] |
| Yelp detect-secrets | Plugin-based secret detection, including high-entropy and provider-specific detectors. [R4] | Apache-2.0. [R4] |
| Presidio | Recognizers for email, phone, cards, IP and person entities; combines patterns, context, checksums and NLP. It supports custom recognizers and NLP engines. [R5] [R6] | MIT for the project; models and dependencies have their own licenses. [R6] |
| Datadog SDS open library | Rust scanning engine, regex rules, keywords and secondary validators. The commercial product's complete rule library should not be assumed to be included. [R7] | Apache-2.0, with third-party notices. [R7] |

Card-like numbers need validation as well as shape matching. Presidio uses a checksum; Luhn reduces false positives but does not prove a number is a real card, as Alloy's UUID example shows. Phone formats vary by region; use region-aware validation and test international formats. Person names are context-dependent; NER is a practical additional signal, not a guarantee. Presidio supports spaCy, Stanza and transformer models, and Laminar uses a token-classification model. All detectors can miss data or over-redact. [R5] [G1] [R6] [LM1]

Keywords, entropy, format checks and nearby context can reduce noise but can also miss secrets without the expected context. Test real-shaped synthetic positives, negatives, punctuation, Unicode, escaping, newlines, fragments and adversarial overlaps. A published boundary-mutation study found substantial differences caused by surrounding characters in its tested secret rules; its result is specific to its tested tools and corpus. [R2] [R8]

## 4. Performance and scanning design

| Design | Evidence and trade-off |
| --- | --- |
| Rust `RegexSet` | Tests many expressions in one search and reports matching rule IDs, including overlaps. It does not return match offsets or captures; rescan matching patterns to replace substrings. This second pass and actual match density matter. [P1] |
| Keyword prefilter | Gitleaks rules can define keywords checked before regex. This is safe only if every real match necessarily contains a selected keyword; otherwise it can create false negatives. [R2] |
| Hyperscan / Vectorscan | Hyperscan combines string and automata matching with SIMD. Its published network-workload evaluation is not a trace-ingest measurement. Architecture, supported regex features, build portability, rule compilation and corpus matter. [P2] |
| Model inference | Laminar documents CPU-intensive ONNX inference and batch/queue controls. It does not give a per-MB cost in the cited configuration. [LM1] |

**Cost per MB:** not found for the listed trace products or a directly comparable PII rule set. No local measurement was made. Datadog says scan time roughly scales with event size and recommends reducing scope and disabling unused rules; that is not a throughput number. [DD2] Benchmark on a quiet machine using representative text sizes, match rates, rules and tenant counts. Report CPU time per MB, throughput, p50/p95 ingest latency, memory, compile/reload cost and correctness; compare against the same ingest path with scanning disabled. My reading: include the cost of locating matches, validation, JSON parsing and replacement, not just a boolean regex search.

## 5. Design choices

| Choice | Evidence and trade-off |
| --- | --- |
| Fixed token vs stable hash | Datadog supports fixed replacement and hashing; Collector supports HMAC. Fixed tokens avoid preserving value equality but can obscure which occurrences were equal. A stable keyed HMAC can group equal inputs but leaks equality and frequency; low-entropy values are guessable if the key is exposed. Key rotation changes grouping. [DD1] [OT1] The leakage and rotation points are my reading. |
| Whole field vs match | OpenInference hides entire categories; Datadog and Collector can replace matches. Whole-field removal is simpler to reason about but loses context; match replacement preserves useful text but depends on detector coverage and overlap handling. [AR1] [DD1] [OT3] |
| Scope | Apply rules to inputs, outputs, tool arguments/results, attributes, metadata, errors and nested values. Mastra's recursive processor is a useful example. Also decide how to handle keys, span names, identifiers, resource attributes, events, binary values and attachments; the sources do not establish that any one processor covers them all. [M1] |
| JSON inside text | Parse valid JSON and walk values when field-path rules are required; serialize safely and define behavior for malformed JSON, escaped values, numeric values, keys and nesting limits. Laminar canonicalizes stringified JSON and Mastra walks JSON strings. Reserialization can change formatting or types; this trade-off is my reading. [LM2] [M1] |
| Per tenant | Resolve a policy from authenticated tenant context, not an untrusted span attribute. Langfuse's callback can receive project/org headers and choose rules. Version policies and make changes atomic; these are recommendations, not a claim about Langfuse's isolation. [L2] |
| Test before activation | Datadog accepts sample data for regex validation. A local dry-run should show transformed synthetic input, rule IDs and match counts, without persisting sample originals; test positive, negative and overlapping cases. A production detect-only mode would retain unmasked values and cannot provide the requested guarantee. [DD2] |
| Audit | Collector exposes counts of masked attributes and optionally their keys; Datadog shows matches per rule. Prefer aggregate per-rule counters and policy version without values or raw samples. Attribute counts are not necessarily match counts. [OT1] [DD2] |

**Proposed first contract, my reading.** Make the selected policy mandatory at a single shared boundary before write-ahead logs and all derived data. Cover every write/import/upsert path, and ensure partial failures cannot persist raw input. Reject invalid rules at configuration time. On runtime errors, reject the affected write rather than silently storing it. Compile policies once and apply deterministic overlap resolution to original match ranges, not sequentially mutated strings. Document whether transformations change equality, schema, summaries and search behavior. A policy change applies to future writes; existing data, backups and previously exported copies require a separate migration/deletion procedure.

Test the guarantee end to end: send synthetic secrets in each supported field and encoded JSON, then inspect reads, search, exports, previews, durable logs and crash recovery. Verify original text is absent and the chosen token is present where expected. Test updates, tenant separation, reloads, invalid rules, failures, overlapping matches, Unicode and large spans. These are design recommendations; no implementation or benchmark was performed for this report.

## 6. Legal and buyer framing

This is a summary of cited public material, not legal advice. GDPR Article 5 requires personal data to be adequate, relevant and limited to what is necessary for the purpose. Article 4 defines pseudonymisation using separately protected additional information. A stable token is not automatically anonymous. [C1]

HHS describes HIPAA de-identification methods and warns that identifiers may occur in free text as well as structured fields. Removing a few regex matches alone does not establish de-identification. [C2]

PCI SSC distinguishes display masking from removing digits in stored PAN. A hidden display can still have the full PAN in storage. Its guidance separately addresses rendering stored PAN unreadable and keyed hashes. [C3] [C4]

Public vendor documentation frames customer needs around preventing sensitive values from leaving an application, centralized policy, retaining useful metrics, and controls for regulated workloads. My reading: buyers need a clear boundary, coverage, failure behavior, retention and proof of operation; the sources do not quantify buyer demand. [L2] [H1] [BT1]

## Sources

Each link below was read on **2026-12-01**.

- [L1] [Langfuse SDK masking](https://langfuse.com/docs/observability/features/masking); [L2] [Langfuse self-hosted ingestion masking](https://langfuse.com/self-hosting/security/data-masking).
- [LS1] [LangSmith client reference](https://langsmith-sdk.readthedocs.io/en/latest/_modules/langsmith/client.html); [LS2] [LangSmith PII removal examples](https://github.com/langchain-ai/langsmith-pii-removal); [LS3] [LangSmith secret redaction](https://docs.langchain.com/langsmith/redact-secrets).
- [LM1] [Laminar Helm configuration](https://github.com/lmnr-ai/lmnr-helm/blob/main/CONFIGURATION.md); [LM2] [Laminar redactor changes](https://github.com/lmnr-ai/lmnr/pull/2357); [LM3] [Laminar access and PII design](https://github.com/lmnr-ai/lmnr/blob/main/docs/internal/rbac.md).
- [DD1] [Datadog Sensitive Data Scanner](https://docs.datadoghq.com/security/sensitive_data_scanner/); [DD2] [Observability Pipelines scanner](https://docs.datadoghq.com/observability_pipelines/processors/sensitive_data_scanner/); [DD3] [Agent Observability data governance](https://docs.datadoghq.com/llm_observability/data_governance/); [DD4] [Scanner setup](https://docs.datadoghq.com/security/sensitive_data_scanner/setup/telemetry_data/).
- [AR1] [OpenInference attribute masking](https://arize.com/docs/ax/observe/tracing/configure/masking-span-attributes); [AR2] [Phoenix overview](https://arize.com/docs/phoenix/); [AR3] [OpenAI Agents SDK tracing with Phoenix](https://arize.com/resources/how-to-trace-the-openai-agents-sdk-with-phoenix/).
- [BT1] [Braintrust conversation privacy and redaction](https://www.braintrust.dev/articles/how-to-analyze-ai-conversations-at-scale); [H1] [Helicone omit logs](https://docs.helicone.ai/features/advanced-usage/omit-logs); [M1] [Mastra sensitive-data filter](https://mastra.ai/blog/introducing-sensitive-data-redaction).
- [OT1] [Collector redaction processor](https://github.com/open-telemetry/opentelemetry-collector-contrib/blob/main/processor/redactionprocessor/README.md); [OT2] [Allow-value precedence report](https://github.com/open-telemetry/opentelemetry-collector-contrib/issues/43826); [OT3] [Overlapping-rule ordering report](https://github.com/open-telemetry/opentelemetry-collector-contrib/issues/49858); [OT4] [Attributes processor](https://github.com/open-telemetry/opentelemetry-collector-contrib/blob/main/processor/attributesprocessor/README.md); [OT5] [Transform processor](https://github.com/open-telemetry/opentelemetry-collector-contrib/blob/main/processor/transformprocessor/README.md).
- [TL1] [OpenLLMetry content privacy](https://traceloop.com/docs/openllmetry/privacy/traces); [G1] [Grafana Alloy log processing](https://grafana.com/docs/grafana-cloud/send-data/alloy/reference/components/loki/loki.process/); [G2] [Tempo CLI redaction](https://grafana.com/docs/tempo/latest/operations/tempo_cli/).
- [S1] [Sentry server-side scrubbing](https://docs.sentry.io/security-legal-pii/scrubbing/server-side-scrubbing/); [S2] [Sentry advanced scrubbing](https://docs.sentry.io/security-legal-pii/scrubbing/advanced-datascrubbing/); [S3] [Sentry organization settings API](https://docs.sentry.io/api/organizations/update-an-organization/).
- [O1] [OpenTelemetry convention guidance](https://opentelemetry.io/docs/specs/semconv/how-to-write-conventions/); [O2] [OpenTelemetry GenAI content example](https://opentelemetry.io/blog/2024/otel-generative-ai/); [O3] [Java agent OpenAI instrumentation](https://explorer.opentelemetry.io/java-agent/instrumentation/openai-java-1.1).
- [R1] [Gitleaks](https://github.com/gitleaks/gitleaks); [R2] [Gitleaks rule source](https://github.com/gitleaks/gitleaks/blob/master/config/rule.go); [R3] [TruffleHog](https://github.com/trufflesecurity/trufflehog); [R4] [detect-secrets](https://github.com/Yelp/detect-secrets).
- [R5] [Presidio supported entities](https://data-privacy-stack.github.io/presidio/supported_entities/); [R6] [Presidio project](https://github.com/data-privacy-stack/presidio); [R7] [Datadog scanner library](https://github.com/DataDog/dd-sensitive-data-scanner); [R8] [Boundary-mutation study](https://arxiv.org/abs/2609.02983).
- [P1] [Rust RegexSet documentation](https://docs.rs/regex/latest/regex/struct.RegexSet.html); [P2] [Hyperscan research paper and talk](https://www.usenix.org/conference/nsdi19/presentation/wang-xiang).
- [C1] [GDPR regulation](https://eur-lex.europa.eu/eli/reg/2016/679/oj/eng/); [C2] [HHS de-identification guidance](https://www.hhs.gov/sites/default/files/ocr/privacy/hipaa/understanding/coveredentities/De-identification/hhs_deid_guidance.pdf); [C3] [PCI SSC masking and truncation](https://www.pcisecuritystandards.org/faqs/1146/); [C4] [PCI SSC PAN guidance](https://www.pcisecuritystandards.org/faqs/1492/).

[L1]: https://langfuse.com/docs/observability/features/masking
[L2]: https://langfuse.com/self-hosting/security/data-masking
[LS1]: https://langsmith-sdk.readthedocs.io/en/latest/_modules/langsmith/client.html
[LS2]: https://github.com/langchain-ai/langsmith-pii-removal
[LS3]: https://docs.langchain.com/langsmith/redact-secrets
[LM1]: https://github.com/lmnr-ai/lmnr-helm/blob/main/CONFIGURATION.md
[LM2]: https://github.com/lmnr-ai/lmnr/pull/2357
[LM3]: https://github.com/lmnr-ai/lmnr/blob/main/docs/internal/rbac.md
[DD1]: https://docs.datadoghq.com/security/sensitive_data_scanner/
[DD2]: https://docs.datadoghq.com/observability_pipelines/processors/sensitive_data_scanner/
[DD3]: https://docs.datadoghq.com/llm_observability/data_governance/
[DD4]: https://docs.datadoghq.com/security/sensitive_data_scanner/setup/telemetry_data/
[AR1]: https://arize.com/docs/ax/observe/tracing/configure/masking-span-attributes
[AR2]: https://arize.com/docs/phoenix/
[AR3]: https://arize.com/resources/how-to-trace-the-openai-agents-sdk-with-phoenix/
[BT1]: https://www.braintrust.dev/articles/how-to-analyze-ai-conversations-at-scale
[H1]: https://docs.helicone.ai/features/advanced-usage/omit-logs
[M1]: https://mastra.ai/blog/introducing-sensitive-data-redaction
[OT1]: https://github.com/open-telemetry/opentelemetry-collector-contrib/blob/main/processor/redactionprocessor/README.md
[OT2]: https://github.com/open-telemetry/opentelemetry-collector-contrib/issues/43826
[OT3]: https://github.com/open-telemetry/opentelemetry-collector-contrib/issues/49858
[OT4]: https://github.com/open-telemetry/opentelemetry-collector-contrib/blob/main/processor/attributesprocessor/README.md
[OT5]: https://github.com/open-telemetry/opentelemetry-collector-contrib/blob/main/processor/transformprocessor/README.md
[TL1]: https://traceloop.com/docs/openllmetry/privacy/traces
[G1]: https://grafana.com/docs/grafana-cloud/send-data/alloy/reference/components/loki/loki.process/
[G2]: https://grafana.com/docs/tempo/latest/operations/tempo_cli/
[S1]: https://docs.sentry.io/security-legal-pii/scrubbing/server-side-scrubbing/
[S2]: https://docs.sentry.io/security-legal-pii/scrubbing/advanced-datascrubbing/
[S3]: https://docs.sentry.io/api/organizations/update-an-organization/
[O1]: https://opentelemetry.io/docs/specs/semconv/how-to-write-conventions/
[O2]: https://opentelemetry.io/blog/2024/otel-generative-ai/
[O3]: https://explorer.opentelemetry.io/java-agent/instrumentation/openai-java-1.1
[R1]: https://github.com/gitleaks/gitleaks
[R2]: https://github.com/gitleaks/gitleaks/blob/master/config/rule.go
[R3]: https://github.com/trufflesecurity/trufflehog
[R4]: https://github.com/Yelp/detect-secrets
[R5]: https://data-privacy-stack.github.io/presidio/supported_entities/
[R6]: https://github.com/data-privacy-stack/presidio
[R7]: https://github.com/DataDog/dd-sensitive-data-scanner
[R8]: https://arxiv.org/abs/2609.02983
[P1]: https://docs.rs/regex/latest/regex/struct.RegexSet.html
[P2]: https://www.usenix.org/conference/nsdi19/presentation/wang-xiang
[C1]: https://eur-lex.europa.eu/eli/reg/2016/679/oj/eng/
[C2]: https://www.hhs.gov/sites/default/files/ocr/privacy/hipaa/understanding/coveredentities/De-identification/hhs_deid_guidance.pdf
[C3]: https://www.pcisecuritystandards.org/faqs/1146/
[C4]: https://www.pcisecuritystandards.org/faqs/1492/
