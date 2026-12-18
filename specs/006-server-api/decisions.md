# Decisions: REST API v1, jobs and governance

Reversible defaults chosen during implementation (D0). Architecture decisions live in `docs/adr/`.

## Policy, approvals and reviewed semantics

- **Policy lives on the project document.** `aiConsent` and `allowSelfApproval` stay top-level
  (existing clients read them); the other fields sit under `policy`. The hash is the sha256 of the
  canonical JSON of the effective policy (defaults filled in), so legacy projects without a stored
  policy hash the same way. An unchanged value creates no version.
- **Consent values.** `aiConsent` is "off" | "local" | "external"; legacy `true` reads as "local"
  and `false` as "off". Every model-backed feature reads it through `api_policy::ai_consent`.
- **requireVerified=false** lets any writer export explicitly (`allowUnverified`); it never marks
  anything verified, and artifacts and bundles exported that way report `unverified: true` forever.
  **strictGate=true** refuses unverified exports whoever asks. **requireSignature=true** refuses
  bundle export on a server without a signing key and requires a signature in `bundles/{id}/verify`.
  **retention** is stored and versioned; expiry is not automated yet (CL-FR-37 gap).
- **Approval requests** expire after `ttlSeconds` (60 s to 7 days, default 1 day). `state` reads
  `expired` once past the expiry; expired requests can be neither approved nor used.
- **Domain reviewers.** `lossPolicy.reviewer` is text inside the mapping and cannot authorize
  anything (its author could name anyone). The project policy's Owner-managed `domainReviewers`
  list decides; empty means every Owner, Admin and Reviewer. The author of a weakening revision
  never approves it, whatever `allowSelfApproval` says; personal mode (one local owner) is exempt.
- **Weakenings are computed against the latest approved, non-revoked version** of the mapping; the
  first version lists every approved assumption (equivalences, tolerances, domain rules, allowed
  loss, complement).
- **Annotation sets** are applied in approval order (a later set replaces the annotations of the
  fields it names), only to the revision whose source digest they were reviewed for. Approving or
  revoking an applied set marks the jobs and bundles of every mapping version built on that
  revision stale (`staleAnnotationSetId`).
- **Approved references** are never fetched: the text is uploaded and pinned by digest. One active
  reference per URI; revoking one leaves existing revisions as they are.
- **Bundle manifest body stays the signed manifest.** `GET /bundles/{id}/manifest` reports
  staleness in `X-ContractLens-Stale` / `X-ContractLens-Unverified` headers instead of adding
  fields, so the body still matches the signature.
- **SSE re-authorization** runs every 2 s; on revocation the stream ends with an `end` event whose
  data is `{"reason": "access revoked"}`.
- **Audit export** streams page by page (500 events) in (`at`, id) order and records
  `audit.export` when it starts and `audit.export.complete` with the number of events sent.
- **GitLab token mode** is opt-in per binding (`auth: gitlab-token`). Deliveries are deduplicated by
  `X-Gitlab-Event-UUID` and by body digest.
