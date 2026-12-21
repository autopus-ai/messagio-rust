# Messagio Rust SDK (`messagio`)

[설치 안내 · Installation](../README.md)

Server-side Rust client for Messagio (crate `messagio`, edition 2021, stable toolchain).

Async on tokio with `reqwest` (rustls with bundled web roots, no default features, so no
HTTP/2, cookies or content decoding), `serde`/`serde_json`, `hmac`/`sha2`, `thiserror` and
`getrandom`. The optional `blocking` feature adds `messagio::blocking::{ApiClient, Client,
CrmIngestClient}`, which drive the same async code on a private current-thread runtime.

Enable the `blocking` feature for the synchronous facade.

## The generated client

`messagio::ApiClient` has one async method per operation of
the Messagio OpenAPI specification, with typed serde models for every request and
answer (`messagio::api::*`; opaque contract shapes are `serde_json::Value`, `number` is a lossless
`serde_json::Number`). See `src/generated`.

```rust
use messagio::api::{ApiClient, WebhookEndpointsEndpointCreate};

let api = ApiClient::builder()
    .public_origin(public_origin)
    .p5_origin(p5_origin)
    .api_key(api_key)                 // <key_id>.<secret>, sent as Authorization: Bearer
    .workspace_id(workspace_id)       // bound once; never a method argument
    .build()?;
let endpoint = api.create_endpoint(&WebhookEndpointsEndpointCreate { /* ... */ }).await?;
```

Path parameters are method arguments, query members a `<Method>Params` struct, the JSON body a
reference to its model, and `idempotency_key: &str` is required wherever the contract requires
`Idempotency-Key` (an empty key is refused before anything is sent). CRM ingest operations use
`crm_ingest_origin` with `ingest_key` (bearer) or `publishable_key` (query member `k`). A custom
`messagio::api::Exchange` replaces the `reqwest` transport (proxies, recorders, test fakes); the
client still applies every answer check to what it returns.

### Optional idempotency keys (email)

The customer email writes (`emails_send`, `emails_batch`, `emails_update`, `emails_cancel`,
`domains_create`, `suppressions_create`, `templates_create`, `templates_versions_create`,
`templates_test`) take `idempotency_key: Option<&str>`, like Resend. `Some(key)` (1-256 visible
ASCII) is sent verbatim. `None` makes the client generate a lowercase UUID v4 for that one call.
Every attempt of a retried call repeats the key. Every failure after the request was built
reports the key it carried as `Error::idempotency_key()`; after an ambiguous failure (a `Network`
error), call again with that key so the server replays the first answer instead of sending twice,
or supply your own key up front. Message sends (SMS, 알림톡, RCS) still require the caller's key.

```rust
match api.emails_send(&email, None).await {
    Ok(sent) => println!("{}", sent.id),
    // The outcome is unknown: retry later with the same key, never a new one.
    Err(e) if e.kind() == ErrorKind::Network => retry_later(e.idempotency_key()),
    Err(e) => return Err(e.into()),
}
```

## Retries

Retries are on by default and apply only to calls that are safe to repeat. The contract's
`x-msgmcp-retry` on each operation decides, so the SDK never works it out from the method or the
key:

| Call | Class | On a 429, a 5xx or a network failure |
|---|---|---|
| `GET` | `safe` | retried |
| `POST` whose `Idempotency-Key` the server deduplicates | `keyed` | retried with the same key and body bytes |
| any other `POST`, `PUT`, `PATCH`, `DELETE` | `never` | one attempt, whatever the settings say |

- Two retries by default (three attempts), 0-5 allowed. The wait before retry n is uniformly random
  in `[base/2, base]` with `base = min(8 s, 500 ms x 2^(n-1))`.
- `Retry-After` in delta-seconds raises the wait. A wait above 30 s, or past the deadline, is not
  taken: the failure returns at once with its Retry-After. An HTTP-date is ignored.
- A retried call has a total deadline from its first attempt: 60 s by default, 90 s at most. Each
  attempt gets at most what remains. With zero retries the deadline does not apply, so a single
  attempt longer than 90 s needs zero retries.
- A P1 guidance of `retryable: false` stops the retries; `retryable: true` widens nothing, so a
  409 `idempotency_in_progress` returns at once for you to read the state.
- The key is made once per call, the body is encoded once, and every failure reports the key and
  how many attempts the call started.

The idempotency key deduplicates acceptance of a request. It does not make delivery exactly-once.

Set it with `ApiClient::builder().max_retries(n).total_timeout(d)`, or
`messagio::Client::with_options(public, p5, key, ClientOptions { .. })` and
`messagio::blocking::Client::with_options(...)`, and per call with `api.with_max_retries(0)`, a copy
that wins. `max_retries: Some(0)` restores one attempt per call. Dropping the future cancels a wait
and sends nothing more.

A custom `Exchange` that overrides only `exchange` may run an attempt longer than its share; a new
attempt still starts only inside the deadline.

## The customer façade

`messagio::Client` keeps the curated methods below with local input checks and projected models;
each one delegates to the generated operation of the same name (`Client::api()` exposes it).
Answers tolerate members the contract does not declare (a newer server may add some) while
every declared member keeps its required, type and enum checks.

```rust
use messagio::{Client, Composition, ErrorKind, MessageType};

let client = Client::new(public_origin, p5_origin, api_key)?;
let input = Composition::new(sender_id, "+821012341234", MessageType::Sms, "Hello");
match client.send(&input, &persisted_idempotency_key).await {
    // Persist message.message_id; delivery_unknown is a state, not a retry signal.
    Ok(message) => println!("{} {}", message.message_id, message.state),
    Err(e) if e.code() == "post_approval_pending" => { /* held for an OWNER/ADMIN: e.approval() */ }
    Err(e) if e.code() == "send_auth_required" => { /* 추가인증 needed: e.send_auth() */ }
    // Network: the outcome is unknown. Reconcile with the same key; a new key can duplicate.
    Err(e) if e.kind() == ErrorKind::Network => {}
    Err(e) => return Err(e.into()),
}
```

Façade methods: `send`, `send_group`, `preview`, `get_message`, `get_message_detail`,
`list_messages`, `search_messages`, `search_messages_with`, `summarize_messages`,
`message_metrics`, `aggregate_messages`, `export_messages`, `create_media`, `get_media`,
`list_senders`, `create_sender`, `get_sender`, `list_sender_history`, `list_suppressions`,
`create_suppression`, `release_suppression`, `get_wallet_balance`, `get_current_pricing`,
`create_quote`, `list_wallet_entries`, `export_wallet_entries`, and `crm::CrmIngest::{track,
identify, batch}`.

## Generated operations

411 operations, generated from the contract.

| Rust method (`ApiClient`) | Operation | Origin | Method/path | Notes |
|---|---|---|---|---|
| `archive_workflow` | `automation.archiveWorkflow` | public | `POST /v1/workspaces/{workspace_id}/automation/workflows/{workflow_id}/archive` |  |
| `cancel_run` | `automation.cancelRun` | public | `POST /v1/workspaces/{workspace_id}/automation/runs/{run_id}/cancel` |  |
| `create_exclusion` | `automation.createExclusion` | public | `POST /v1/workspaces/{workspace_id}/automation-exclusions` | idempotency key |
| `create_exclusion_link` | `automation.createExclusionLink` | public | `POST /v1/workspaces/{workspace_id}/automation-exclusions/links` | idempotency key |
| `create_routine_event` | `automation.createRoutineEvent` | public | `POST /v1/workspaces/{workspace_id}/automation-routines/{feature_key}/events` | idempotency key, 202 pending |
| `get_commerce_connection` | `automation.getCommerceConnection` | public | `GET /v1/workspaces/{workspace_id}/automation/commerce/connections/{connection_id}` |  |
| `get_run` | `automation.getRun` | public | `GET /v1/workspaces/{workspace_id}/automation/runs/{run_id}` |  |
| `get_workflow` | `automation.getWorkflow` | public | `GET /v1/workspaces/{workspace_id}/automation/workflows/{workflow_id}` |  |
| `get_workflow_version` | `automation.getWorkflowVersion` | public | `GET /v1/workspaces/{workspace_id}/automation/workflows/{workflow_id}/versions/{version}` |  |
| `list_activation_requests` | `automation.listActivationRequests` | public | `GET /v1/workspaces/{workspace_id}/automation/activation-requests` |  |
| `list_commerce_connections` | `automation.listCommerceConnections` | public | `GET /v1/workspaces/{workspace_id}/automation/commerce/connections` |  |
| `list_exclusions` | `automation.listExclusions` | public | `GET /v1/workspaces/{workspace_id}/automation-exclusions` |  |
| `list_routine_pending_preview` | `automation.listRoutinePendingPreview` | public | `GET /v1/workspaces/{workspace_id}/automation-routines/{feature_key}/pending-preview` |  |
| `list_routines` | `automation.listRoutines` | public | `GET /v1/workspaces/{workspace_id}/automation-routines` |  |
| `list_runs` | `automation.listRuns` | public | `GET /v1/workspaces/{workspace_id}/automation/runs` |  |
| `list_workflows` | `automation.listWorkflows` | public | `GET /v1/workspaces/{workspace_id}/automation/workflows` |  |
| `pause_workflow` | `automation.pauseWorkflow` | public | `POST /v1/workspaces/{workspace_id}/automation/workflows/{workflow_id}/pause` |  |
| `preview_workflow` | `automation.previewWorkflow` | public | `POST /v1/workspaces/{workspace_id}/automation/workflows/{workflow_id}/preview` |  |
| `release_exclusion` | `automation.releaseExclusion` | public | `POST /v1/workspaces/{workspace_id}/automation-exclusions/{exclusion_id}/release` | idempotency key |
| `create_quote` | `billing.createQuote` | public | `POST /v1/pricing/quotes` | idempotency key |
| `export_wallet_entries` | `billing.exportWalletEntries` | public | `GET /v1/wallet/entries/export` |  |
| `get_current_pricing` | `billing.getCurrentPricing` | public | `GET /v1/pricing/rates` |  |
| `get_proof_document` | `billing.getProofDocument` | public | `GET /v1/workspaces/{workspace_id}/proof-documents/{document_id}` |  |
| `get_wallet_balance` | `billing.getWalletBalance` | public | `GET /v1/wallet/balance` |  |
| `list_auto_recharge_attempts` | `billing.listAutoRechargeAttempts` | public | `GET /v1/workspaces/{workspace_id}/auto-recharge-attempts` |  |
| `list_auto_recharge_settings` | `billing.listAutoRechargeSettings` | public | `GET /v1/workspaces/{workspace_id}/auto-recharge-settings` |  |
| `list_granted_credit` | `billing.listGrantedCredit` | public | `GET /v1/workspaces/{workspace_id}/granted-credit` |  |
| `list_proof_document_view` | `billing.listProofDocumentView` | public | `GET /v1/workspaces/{workspace_id}/proof-documents/{document_id}/view` |  |
| `list_proof_documents` | `billing.listProofDocuments` | public | `GET /v1/workspaces/{workspace_id}/proof-documents` |  |
| `list_purchased_balance_expiry` | `billing.listPurchasedBalanceExpiry` | public | `GET /v1/workspaces/{workspace_id}/purchased-balance-expiry` |  |
| `list_settlement_periods` | `billing.listSettlementPeriods` | public | `GET /v1/workspaces/{workspace_id}/settlement-periods` |  |
| `list_virtual_account` | `billing.listVirtualAccount` | public | `GET /v1/workspaces/{workspace_id}/virtual-account` |  |
| `list_wallet_alert_settings` | `billing.listWalletAlertSettings` | public | `GET /v1/workspaces/{workspace_id}/wallet-alert-settings` |  |
| `list_wallet_entries` | `billing.listWalletEntries` | public | `GET /v1/wallet/entries` |  |
| `broadcasts_cancel` | `broadcasts.cancel` | public | `POST /v1/broadcasts/{id}/cancel` |  |
| `broadcasts_create` | `broadcasts.create` | public | `POST /v1/broadcasts` | optional idempotency key |
| `broadcasts_get` | `broadcasts.get` | public | `GET /v1/broadcasts/{id}` |  |
| `broadcasts_list` | `broadcasts.list` | public | `GET /v1/broadcasts` |  |
| `broadcasts_recipients` | `broadcasts.recipients` | public | `GET /v1/broadcasts/{id}/recipients` |  |
| `broadcasts_send` | `broadcasts.send` | public | `POST /v1/broadcasts/{id}/send` | optional idempotency key |
| `broadcasts_update` | `broadcasts.update` | public | `PATCH /v1/broadcasts/{id}` |  |
| `get_kakao_profile` | `channels.getKakaoProfile` | public | `GET /v1/workspaces/{workspace_id}/kakao/profiles/{profile_id}` |  |
| `get_navertalk_partner_account` | `channels.getNavertalkPartnerAccount` | public | `GET /v1/workspaces/{workspace_id}/navertalk/partner-accounts/{partner_account_id}` |  |
| `get_rcs_connection_brand_rcs_statistics` | `channels.getRcsConnectionBrandRcsStatistics` | public | `GET /v1/workspaces/{workspace_id}/rcs/connections/{connection_id}/brands/{brand_id}/rcs-statistics/{kind}` |  |
| `get_rcs_connection_brand_template_fallback` | `channels.getRcsConnectionBrandTemplateFallback` | public | `GET /v1/workspaces/{workspace_id}/rcs/connections/{connection_id}/brands/{brand_id}/template-fallbacks/{messagebase_id}` |  |
| `list_kakao_profile_ad_channel` | `channels.listKakaoProfileAdChannel` | public | `GET /v1/workspaces/{workspace_id}/kakao-profiles/{profile_id}/ad-channel` |  |
| `list_kakao_profile_ad_channel_eligibility` | `channels.listKakaoProfileAdChannelEligibility` | public | `GET /v1/workspaces/{workspace_id}/kakao-profiles/{profile_id}/ad-channel/eligibility` |  |
| `list_kakao_profile_group_assignments` | `channels.listKakaoProfileGroupAssignments` | public | `GET /v1/workspaces/{workspace_id}/kakao/profiles/{profile_id}/group-assignments` |  |
| `list_kakao_profiles` | `channels.listKakaoProfiles` | public | `GET /v1/workspaces/{workspace_id}/kakao/profiles` |  |
| `list_navertalk_partner_accounts` | `channels.listNavertalkPartnerAccounts` | public | `GET /v1/workspaces/{workspace_id}/navertalk/partner-accounts` |  |
| `list_rcs_connection_brand_brand_layouts` | `channels.listRcsConnectionBrandBrandLayouts` | public | `GET /v1/workspaces/{workspace_id}/rcs/connections/{connection_id}/brands/{brand_id}/brand-layouts` |  |
| `list_rcs_connection_brand_chatbot_admin_availability` | `channels.listRcsConnectionBrandChatbotAdminAvailability` | public | `GET /v1/workspaces/{workspace_id}/rcs/connections/{connection_id}/brands/{brand_id}/chatbot-admin/{chatbot_id}/availability` |  |
| `list_rcs_connection_brand_template_fallbacks` | `channels.listRcsConnectionBrandTemplateFallbacks` | public | `GET /v1/workspaces/{workspace_id}/rcs/connections/{connection_id}/brands/{brand_id}/template-fallbacks` |  |
| `apply_import` | `contacts.applyImport` | public | `POST /v1/workspaces/{workspace_id}/contact-imports/{import_id}/apply` | idempotency key |
| `cancel_import` | `contacts.cancelImport` | public | `POST /v1/workspaces/{workspace_id}/contact-imports/{resource_id}/cancel` | idempotency key |
| `cancel_transfer_job` | `contacts.cancelTransferJob` | public | `POST /v1/workspaces/{workspace_id}/contact-transfer-jobs/{resource_id}/cancel` | idempotency key |
| `clean_group_membership` | `contacts.cleanGroupMembership` | public | `POST /v1/workspaces/{workspace_id}/group-memberships:clean` | idempotency key |
| `clean_preview_group_membership` | `contacts.cleanPreviewGroupMembership` | public | `POST /v1/workspaces/{workspace_id}/group-memberships:clean-preview` |  |
| `compare_group` | `contacts.compareGroup` | public | `GET /v1/workspaces/{workspace_id}/groups:compare` |  |
| `copy_group_membership` | `contacts.copyGroupMembership` | public | `POST /v1/workspaces/{workspace_id}/group-memberships:copy` | idempotency key |
| `contacts_create` | `contacts.create` | public | `POST /v1/contacts` | optional idempotency key |
| `create_block` | `contacts.createBlock` | public | `POST /v1/workspaces/{workspace_id}/contact-blocks` | idempotency key |
| `create_contact` | `contacts.createContact` | public | `POST /v1/workspaces/{workspace_id}/contacts` | idempotency key |
| `create_group` | `contacts.createGroup` | public | `POST /v1/workspaces/{workspace_id}/groups` | idempotency key |
| `create_import` | `contacts.createImport` | public | `POST /v1/workspaces/{workspace_id}/contact-imports` | idempotency key |
| `create_import_upload` | `contacts.createImportUpload` | public | `POST /v1/workspaces/{workspace_id}/contact-import-uploads` | idempotency key |
| `create_import_upload_content` | `contacts.createImportUploadContent` | public | `POST /v1/workspaces/{workspace_id}/contact-import-uploads/{resource_id}/content` | idempotency key |
| `create_recipient_file` | `contacts.createRecipientFile` | public | `POST /v1/workspaces/{workspace_id}/recipient-files` |  |
| `create_recipient_file_input` | `contacts.createRecipientFileInput` | public | `POST /v1/workspaces/{workspace_id}/recipient-file-inputs` |  |
| `create_unsubscribe080_import` | `contacts.createUnsubscribe080Import` | public | `POST /v1/workspaces/{workspace_id}/unsubscribe-080-imports` | idempotency key |
| `delete_block` | `contacts.deleteBlock` | public | `DELETE /v1/workspaces/{workspace_id}/contact-blocks/{resource_id}` | idempotency key |
| `delete_contact` | `contacts.deleteContact` | public | `DELETE /v1/workspaces/{workspace_id}/contacts/{contact_id}` | idempotency key |
| `delete_group` | `contacts.deleteGroup` | public | `DELETE /v1/workspaces/{workspace_id}/groups/{group_id}` | idempotency key |
| `delete_group_member` | `contacts.deleteGroupMember` | public | `DELETE /v1/workspaces/{workspace_id}/groups/{group_id}/members/{contact_id}` | idempotency key |
| `contacts_get` | `contacts.get` | public | `GET /v1/contacts/{id}` |  |
| `get_block` | `contacts.getBlock` | public | `GET /v1/workspaces/{workspace_id}/contact-blocks/{resource_id}` |  |
| `get_contact` | `contacts.getContact` | public | `GET /v1/workspaces/{workspace_id}/contacts/{contact_id}` |  |
| `get_group` | `contacts.getGroup` | public | `GET /v1/workspaces/{workspace_id}/groups/{group_id}` |  |
| `get_import` | `contacts.getImport` | public | `GET /v1/workspaces/{workspace_id}/contact-imports/{import_id}` |  |
| `get_recipient_file` | `contacts.getRecipientFile` | public | `GET /v1/workspaces/{workspace_id}/recipient-files/{file_id}` |  |
| `get_recipient_file_restore` | `contacts.getRecipientFileRestore` | public | `GET /v1/workspaces/{workspace_id}/recipient-file-restores/{restore_id}` |  |
| `get_transfer_job` | `contacts.getTransferJob` | public | `GET /v1/workspaces/{workspace_id}/contact-transfer-jobs/{resource_id}` |  |
| `import_import_upload` | `contacts.importImportUpload` | public | `POST /v1/workspaces/{workspace_id}/contact-import-uploads/{resource_id}/import` | idempotency key |
| `contacts_list` | `contacts.list` | public | `GET /v1/contacts` |  |
| `list_blocklist_unification` | `contacts.listBlocklistUnification` | public | `GET /v1/workspaces/{workspace_id}/blocklist-unification` |  |
| `list_blocks` | `contacts.listBlocks` | public | `GET /v1/workspaces/{workspace_id}/contact-blocks` |  |
| `list_contacts` | `contacts.listContacts` | public | `GET /v1/workspaces/{workspace_id}/contacts` |  |
| `list_groups` | `contacts.listGroups` | public | `GET /v1/workspaces/{workspace_id}/groups` |  |
| `list_import_report` | `contacts.listImportReport` | public | `GET /v1/workspaces/{workspace_id}/contact-imports/{resource_id}/report` |  |
| `list_import_rows` | `contacts.listImportRows` | public | `GET /v1/workspaces/{workspace_id}/contact-imports/{import_id}/rows` |  |
| `list_imports` | `contacts.listImports` | public | `GET /v1/workspaces/{workspace_id}/contact-imports` |  |
| `list_transfer_jobs` | `contacts.listTransferJobs` | public | `GET /v1/workspaces/{workspace_id}/contact-transfer-jobs` |  |
| `move_group_membership` | `contacts.moveGroupMembership` | public | `POST /v1/workspaces/{workspace_id}/group-memberships:move` | idempotency key |
| `peek_import_upload` | `contacts.peekImportUpload` | public | `GET /v1/workspaces/{workspace_id}/contact-import-uploads/{resource_id}/peek` |  |
| `contacts_remove` | `contacts.remove` | public | `DELETE /v1/contacts/{id}` |  |
| `remove_group_membership` | `contacts.removeGroupMembership` | public | `POST /v1/workspaces/{workspace_id}/group-memberships:remove` | idempotency key |
| `restore_block` | `contacts.restoreBlock` | public | `POST /v1/workspaces/{workspace_id}/contact-blocks/{resource_id}/restore` | idempotency key |
| `restore_contact` | `contacts.restoreContact` | public | `POST /v1/workspaces/{workspace_id}/contacts/{contact_id}/restore` | idempotency key |
| `restore_group` | `contacts.restoreGroup` | public | `POST /v1/workspaces/{workspace_id}/groups/{group_id}/restore` | idempotency key |
| `restore_recipient_file_input` | `contacts.restoreRecipientFileInput` | public | `POST /v1/workspaces/{workspace_id}/recipient-file-inputs/{input_id}/restore` |  |
| `search_address_book` | `contacts.searchAddressBook` | public | `GET /v1/workspaces/{workspace_id}/address-book/search` |  |
| `set_group_member` | `contacts.setGroupMember` | public | `PUT /v1/workspaces/{workspace_id}/groups/{group_id}/members/{contact_id}` | idempotency key |
| `contacts_update` | `contacts.update` | public | `PATCH /v1/contacts/{id}` |  |
| `update_contact` | `contacts.updateContact` | public | `PATCH /v1/workspaces/{workspace_id}/contacts/{contact_id}` | idempotency key |
| `update_group` | `contacts.updateGroup` | public | `PATCH /v1/workspaces/{workspace_id}/groups/{group_id}` | idempotency key |
| `archive_onsite_message` | `crm.archiveOnsiteMessage` | public | `DELETE /v1/workspaces/{workspace_id}/crm/onsite-messages/{message_id}` |  |
| `count_segment` | `crm.countSegment` | public | `POST /v1/workspaces/{workspace_id}/crm/segments:count` |  |
| `create_attribute` | `crm.createAttribute` | public | `POST /v1/workspaces/{workspace_id}/crm/attributes` |  |
| `create_conversion_goal` | `crm.createConversionGoal` | public | `POST /v1/workspaces/{workspace_id}/crm/conversion-goals` |  |
| `create_event_name` | `crm.createEventName` | public | `POST /v1/workspaces/{workspace_id}/crm/event-names` | idempotency key |
| `create_form` | `crm.createForm` | public | `POST /v1/workspaces/{workspace_id}/crm/forms` | idempotency key |
| `create_form_submission_review` | `crm.createFormSubmissionReview` | public | `POST /v1/workspaces/{workspace_id}/crm/forms/{form_id}/submissions/{submission_id}/review` |  |
| `create_onsite_message` | `crm.createOnsiteMessage` | public | `POST /v1/workspaces/{workspace_id}/crm/onsite-messages` | idempotency key |
| `create_score_rule` | `crm.createScoreRule` | public | `POST /v1/workspaces/{workspace_id}/crm/score-rules` | idempotency key |
| `create_segment` | `crm.createSegment` | public | `POST /v1/workspaces/{workspace_id}/crm/segments` | idempotency key |
| `create_tag` | `crm.createTag` | public | `POST /v1/workspaces/{workspace_id}/crm/tags` | idempotency key |
| `create_topic` | `crm.createTopic` | public | `POST /v1/workspaces/{workspace_id}/crm/topics` |  |
| `delete_contact_tag` | `crm.deleteContactTag` | public | `DELETE /v1/workspaces/{workspace_id}/crm/contacts/{contact_id}/tags/{tag_id}` |  |
| `delete_form` | `crm.deleteForm` | public | `DELETE /v1/workspaces/{workspace_id}/crm/forms/{form_id}` |  |
| `delete_profile` | `crm.deleteProfile` | public | `DELETE /v1/workspaces/{workspace_id}/crm/profiles/{profile_id}` |  |
| `delete_score_rule` | `crm.deleteScoreRule` | public | `DELETE /v1/workspaces/{workspace_id}/crm/score-rules/{rule_id}` |  |
| `delete_segment` | `crm.deleteSegment` | public | `DELETE /v1/workspaces/{workspace_id}/crm/segments/{segment_id}` |  |
| `delete_tag` | `crm.deleteTag` | public | `DELETE /v1/workspaces/{workspace_id}/crm/tags/{tag_id}` |  |
| `delete_topic` | `crm.deleteTopic` | public | `DELETE /v1/workspaces/{workspace_id}/crm/topics/{topic_id}` |  |
| `export_profile` | `crm.exportProfile` | public | `GET /v1/workspaces/{workspace_id}/crm/profiles/{profile_id}/export` |  |
| `get_agent_settings` | `crm.getAgentSettings` | public | `GET /v1/workspaces/{workspace_id}/crm/agent-settings` |  |
| `get_conversion_goal` | `crm.getConversionGoal` | public | `GET /v1/workspaces/{workspace_id}/crm/conversion-goals/{goal_id}` |  |
| `get_form` | `crm.getForm` | public | `GET /v1/workspaces/{workspace_id}/crm/forms/{form_id}` |  |
| `get_frequency_policy` | `crm.getFrequencyPolicy` | public | `GET /v1/workspaces/{workspace_id}/crm/frequency-policy` |  |
| `get_onsite_message` | `crm.getOnsiteMessage` | public | `GET /v1/workspaces/{workspace_id}/crm/onsite-messages/{message_id}` |  |
| `get_onsite_message_results` | `crm.getOnsiteMessageResults` | public | `GET /v1/workspaces/{workspace_id}/crm/onsite-messages/{message_id}/results` |  |
| `get_profile` | `crm.getProfile` | public | `GET /v1/workspaces/{workspace_id}/crm/profiles/{profile_id}` |  |
| `get_profile_import` | `crm.getProfileImport` | public | `GET /v1/workspaces/{workspace_id}/crm/imports/{import_id}` |  |
| `get_profile_import_report` | `crm.getProfileImportReport` | public | `GET /v1/workspaces/{workspace_id}/crm/imports/{import_id}/report` |  |
| `get_segment` | `crm.getSegment` | public | `GET /v1/workspaces/{workspace_id}/crm/segments/{segment_id}` |  |
| `list_attributes` | `crm.listAttributes` | public | `GET /v1/workspaces/{workspace_id}/crm/attributes` |  |
| `list_campaigns` | `crm.listCampaigns` | public | `GET /v1/workspaces/{workspace_id}/crm/campaigns` |  |
| `list_contact_sends` | `crm.listContactSends` | public | `GET /v1/workspaces/{workspace_id}/crm/contacts/{contact_id}/sends` |  |
| `list_contact_tags` | `crm.listContactTags` | public | `GET /v1/workspaces/{workspace_id}/crm/contacts/{contact_id}/tags` |  |
| `list_conversion_goals` | `crm.listConversionGoals` | public | `GET /v1/workspaces/{workspace_id}/crm/conversion-goals` |  |
| `list_event_names` | `crm.listEventNames` | public | `GET /v1/workspaces/{workspace_id}/crm/event-names` |  |
| `list_events` | `crm.listEvents` | public | `GET /v1/workspaces/{workspace_id}/crm/events` |  |
| `list_form_submissions` | `crm.listFormSubmissions` | public | `GET /v1/workspaces/{workspace_id}/crm/forms/{form_id}/submissions` |  |
| `list_forms` | `crm.listForms` | public | `GET /v1/workspaces/{workspace_id}/crm/forms` |  |
| `list_onsite_messages` | `crm.listOnsiteMessages` | public | `GET /v1/workspaces/{workspace_id}/crm/onsite-messages` |  |
| `list_profile` | `crm.listProfile` | public | `POST /v1/workspaces/{workspace_id}/crm/profiles:list` |  |
| `list_profile_import_rows` | `crm.listProfileImportRows` | public | `GET /v1/workspaces/{workspace_id}/crm/imports/{import_id}/rows` |  |
| `list_profile_imports` | `crm.listProfileImports` | public | `GET /v1/workspaces/{workspace_id}/crm/imports` |  |
| `list_profile_score` | `crm.listProfileScore` | public | `GET /v1/workspaces/{workspace_id}/crm/profiles/{profile_id}/score` |  |
| `list_profile_tags` | `crm.listProfileTags` | public | `GET /v1/workspaces/{workspace_id}/crm/profiles/{profile_id}/tags` |  |
| `list_profile_topics` | `crm.listProfileTopics` | public | `GET /v1/workspaces/{workspace_id}/crm/profiles/{profile_id}/topics` |  |
| `list_profile_touches` | `crm.listProfileTouches` | public | `GET /v1/workspaces/{workspace_id}/crm/profiles/{profile_id}/touches` |  |
| `list_score_rules` | `crm.listScoreRules` | public | `GET /v1/workspaces/{workspace_id}/crm/score-rules` |  |
| `list_score_settings` | `crm.listScoreSettings` | public | `GET /v1/workspaces/{workspace_id}/crm/score-settings` |  |
| `list_segments` | `crm.listSegments` | public | `GET /v1/workspaces/{workspace_id}/crm/segments` |  |
| `list_settings` | `crm.listSettings` | public | `GET /v1/workspaces/{workspace_id}/crm/settings` |  |
| `list_tags` | `crm.listTags` | public | `GET /v1/workspaces/{workspace_id}/crm/tags` |  |
| `list_topics` | `crm.listTopics` | public | `GET /v1/workspaces/{workspace_id}/crm/topics` |  |
| `list_usage` | `crm.listUsage` | public | `GET /v1/workspaces/{workspace_id}/crm/usage` |  |
| `set_contact_tag` | `crm.setContactTag` | public | `PUT /v1/workspaces/{workspace_id}/crm/contacts/{contact_id}/tags/{tag_id}` |  |
| `tag_profile` | `crm.tagProfile` | public | `PUT /v1/workspaces/{workspace_id}/crm/profiles/{profile_id}/tags/{tag_id}` |  |
| `tag_profiles` | `crm.tagProfiles` | public | `POST /v1/workspaces/{workspace_id}/crm/tags/{tag_id}/profiles` |  |
| `untag_profile` | `crm.untagProfile` | public | `DELETE /v1/workspaces/{workspace_id}/crm/profiles/{profile_id}/tags/{tag_id}` |  |
| `update_attribute` | `crm.updateAttribute` | public | `PATCH /v1/workspaces/{workspace_id}/crm/attributes/{key}` |  |
| `update_conversion_goal` | `crm.updateConversionGoal` | public | `PATCH /v1/workspaces/{workspace_id}/crm/conversion-goals/{goal_id}` |  |
| `update_event_name` | `crm.updateEventName` | public | `PATCH /v1/workspaces/{workspace_id}/crm/event-names/{name_id}` |  |
| `update_form` | `crm.updateForm` | public | `PATCH /v1/workspaces/{workspace_id}/crm/forms/{form_id}` |  |
| `update_onsite_message` | `crm.updateOnsiteMessage` | public | `PATCH /v1/workspaces/{workspace_id}/crm/onsite-messages/{message_id}` |  |
| `update_score_rule` | `crm.updateScoreRule` | public | `PATCH /v1/workspaces/{workspace_id}/crm/score-rules/{rule_id}` |  |
| `update_score_settings` | `crm.updateScoreSettings` | public | `PATCH /v1/workspaces/{workspace_id}/crm/score-settings` |  |
| `update_segment` | `crm.updateSegment` | public | `PATCH /v1/workspaces/{workspace_id}/crm/segments/{segment_id}` |  |
| `update_tag` | `crm.updateTag` | public | `PATCH /v1/workspaces/{workspace_id}/crm/tags/{tag_id}` |  |
| `update_topic` | `crm.updateTopic` | public | `PATCH /v1/workspaces/{workspace_id}/crm/topics/{topic_id}` |  |
| `batch` | `crmIngest.batch` | crm_ingest | `POST /v1/batch` |  |
| `create_client_batch` | `crmIngest.createClientBatch` | crm_ingest | `POST /v1/client/batch` |  |
| `identify` | `crmIngest.identify` | crm_ingest | `POST /v1/identify` |  |
| `track` | `crmIngest.track` | crm_ingest | `POST /v1/track` |  |
| `domains_auto_configure` | `domains.autoConfigure` | public | `POST /v1/domains/{id}/auto-configure` |  |
| `domains_bimi` | `domains.bimi` | public | `GET /v1/domains/{id}/bimi` |  |
| `domains_create` | `domains.create` | public | `POST /v1/domains` | optional idempotency key |
| `domains_dmarc` | `domains.dmarc` | public | `GET /v1/domains/{id}/dmarc` |  |
| `domains_get` | `domains.get` | public | `GET /v1/domains/{id}` |  |
| `domains_list` | `domains.list` | public | `GET /v1/domains` |  |
| `domains_remove` | `domains.remove` | public | `DELETE /v1/domains/{id}` |  |
| `domains_update` | `domains.update` | public | `PATCH /v1/domains/{id}` |  |
| `domains_verify` | `domains.verify` | public | `POST /v1/domains/{id}/verify` |  |
| `email_images_list` | `emailImages.list` | public | `GET /v1/email-images` |  |
| `email_images_upload` | `emailImages.upload` | public | `POST /v1/email-images` | optional idempotency key |
| `emails_batch` | `emails.batch` | public | `POST /v1/emails/batch` | optional idempotency key |
| `emails_cancel` | `emails.cancel` | public | `POST /v1/emails/{id}/cancel` | optional idempotency key |
| `emails_batches_cancel` | `emails.cancelBatch` | public | `POST /v1/emails/batches/{batch_id}/cancel` | optional idempotency key |
| `emails_get` | `emails.get` | public | `GET /v1/emails/{id}` |  |
| `emails_batches_get` | `emails.getBatch` | public | `GET /v1/emails/batches/{batch_id}` |  |
| `emails_list` | `emails.list` | public | `GET /v1/emails` |  |
| `emails_send` | `emails.send` | public | `POST /v1/emails` | optional idempotency key |
| `emails_update` | `emails.update` | public | `PATCH /v1/emails/{id}` | optional idempotency key |
| `emails_batches_update` | `emails.updateBatch` | public | `PATCH /v1/emails/batches/{batch_id}` | optional idempotency key |
| `inbound_routes_changes` | `inboundRoutes.changes` | public | `GET /v1/inbound-routes/changes` |  |
| `inbound_routes_create` | `inboundRoutes.create` | public | `POST /v1/inbound-routes` | optional idempotency key |
| `inbound_routes_get` | `inboundRoutes.get` | public | `GET /v1/inbound-routes/{id}` |  |
| `inbound_routes_list` | `inboundRoutes.list` | public | `GET /v1/inbound-routes` |  |
| `inbound_routes_remove` | `inboundRoutes.remove` | public | `DELETE /v1/inbound-routes/{id}` |  |
| `inbound_routes_simulate` | `inboundRoutes.simulate` | public | `POST /v1/inbound-routes/simulate` |  |
| `inbound_routes_update` | `inboundRoutes.update` | public | `PATCH /v1/inbound-routes/{id}` |  |
| `aggregate_messages` | `messages.aggregateMessages` | p5 | `GET /v1/messages/aggregate` |  |
| `cancel_kakao_alimtalk_message` | `messages.cancelKakaoAlimtalkMessage` | public | `POST /v1/workspaces/{workspace_id}/kakao/alimtalk/messages/{message_id}/cancel` | 202 pending |
| `cancel_kakao_alimtalk_message_group` | `messages.cancelKakaoAlimtalkMessageGroup` | public | `POST /v1/workspaces/{workspace_id}/kakao/alimtalk/message-groups/{group_id}/cancel` | 202 pending |
| `cancel_kakao_brand_message` | `messages.cancelKakaoBrandMessage` | public | `POST /v1/workspaces/{workspace_id}/kakao/brand-messages/{message_id}/cancel` | idempotency key, 202 pending |
| `cancel_kakao_brand_message_group` | `messages.cancelKakaoBrandMessageGroup` | public | `POST /v1/workspaces/{workspace_id}/kakao/brand-message-groups/{group_id}/cancel` | idempotency key, 202 pending |
| `cancel_navertalk_message` | `messages.cancelNavertalkMessage` | public | `POST /v1/workspaces/{workspace_id}/navertalk/messages/{message_id}/cancel` | 202 pending |
| `cancel_navertalk_message_group` | `messages.cancelNavertalkMessageGroup` | public | `POST /v1/workspaces/{workspace_id}/navertalk/message-groups/{group_id}/cancel` | 202 pending |
| `cancel_rcs_message` | `messages.cancelRcsMessage` | public | `POST /v1/workspaces/{workspace_id}/rcs/messages/{message_id}/cancel` | idempotency key, 202 pending |
| `cancel_rcs_message_group` | `messages.cancelRcsMessageGroup` | public | `POST /v1/workspaces/{workspace_id}/rcs/message-groups/{group_id}/cancel` | idempotency key, 202 pending |
| `create_audience_snapshot` | `messages.createAudienceSnapshot` | public | `POST /v1/workspaces/{workspace_id}/audience-snapshots` |  |
| `create_batch` | `messages.createBatch` | public | `POST /v1/workspaces/{workspace_id}/message-batches` | idempotency key, 202 pending |
| `create_kakao_alimtalk_message` | `messages.createKakaoAlimtalkMessage` | public | `POST /v1/workspaces/{workspace_id}/kakao/alimtalk/messages` | idempotency key, 202 pending |
| `create_kakao_alimtalk_message_group` | `messages.createKakaoAlimtalkMessageGroup` | public | `POST /v1/workspaces/{workspace_id}/kakao/alimtalk/message-groups` | idempotency key, 202 pending |
| `create_kakao_brand_message` | `messages.createKakaoBrandMessage` | public | `POST /v1/workspaces/{workspace_id}/kakao/brand-messages` | idempotency key, 202 pending |
| `create_kakao_brand_message_group` | `messages.createKakaoBrandMessageGroup` | public | `POST /v1/workspaces/{workspace_id}/kakao/brand-message-groups` | idempotency key, 202 pending |
| `create_kakao_broadcast` | `messages.createKakaoBroadcast` | public | `POST /v1/workspaces/{workspace_id}/kakao/broadcasts` | 202 pending |
| `create_kakao_broadcast_estimate` | `messages.createKakaoBroadcastEstimate` | public | `POST /v1/workspaces/{workspace_id}/kakao/broadcast-estimates` |  |
| `create_kakao_broadcast_termination` | `messages.createKakaoBroadcastTermination` | public | `POST /v1/workspaces/{workspace_id}/kakao/broadcasts/{broadcast_id}/termination` | 202 pending |
| `create_kakao_send_group_cancellation` | `messages.createKakaoSendGroupCancellation` | public | `POST /v1/workspaces/{workspace_id}/kakao/send-groups/{group_id}/cancellation` | 202 pending |
| `create_media` | `messages.createMedia` | p5 | `POST /v1/media` | idempotency key |
| `create_navertalk_message` | `messages.createNavertalkMessage` | public | `POST /v1/workspaces/{workspace_id}/navertalk/messages` | idempotency key, 202 pending |
| `create_navertalk_message_group` | `messages.createNavertalkMessageGroup` | public | `POST /v1/workspaces/{workspace_id}/navertalk/message-groups` | idempotency key, 202 pending |
| `create_rcs_message` | `messages.createRcsMessage` | public | `POST /v1/workspaces/{workspace_id}/rcs/messages` | idempotency key, 202 pending |
| `create_rcs_message_group` | `messages.createRcsMessageGroup` | public | `POST /v1/workspaces/{workspace_id}/rcs/message-groups` | idempotency key, 202 pending |
| `create_workspace_message_group` | `messages.createWorkspaceMessageGroup` | public | `POST /v1/workspaces/{workspace_id}/message-groups` | idempotency key, 202 pending |
| `dispatch_now_kakao_send_group` | `messages.dispatchNowKakaoSendGroup` | public | `POST /v1/workspaces/{workspace_id}/kakao/send-groups/{group_id}/dispatch-now` | 202 pending |
| `estimate_message_group` | `messages.estimateMessageGroup` | public | `POST /v1/workspaces/{workspace_id}/message-estimates` |  |
| `export_messages` | `messages.exportMessages` | p5 | `GET /v1/messages/export` |  |
| `get_batch` | `messages.getBatch` | public | `GET /v1/workspaces/{workspace_id}/message-batches/{batch_id}` |  |
| `get_kakao_alimtalk_message` | `messages.getKakaoAlimtalkMessage` | public | `GET /v1/workspaces/{workspace_id}/kakao/alimtalk/messages/{message_id}` |  |
| `get_kakao_alimtalk_message_group` | `messages.getKakaoAlimtalkMessageGroup` | public | `GET /v1/workspaces/{workspace_id}/kakao/alimtalk/message-groups/{group_id}` |  |
| `get_kakao_brand_message` | `messages.getKakaoBrandMessage` | public | `GET /v1/workspaces/{workspace_id}/kakao/brand-messages/{message_id}` |  |
| `get_kakao_brand_message_group` | `messages.getKakaoBrandMessageGroup` | public | `GET /v1/workspaces/{workspace_id}/kakao/brand-message-groups/{group_id}` |  |
| `get_kakao_broadcast` | `messages.getKakaoBroadcast` | public | `GET /v1/workspaces/{workspace_id}/kakao/broadcasts/{broadcast_id}` |  |
| `get_media` | `messages.getMedia` | p5 | `GET /v1/media/{media_id}` |  |
| `get_message` | `messages.getMessage` | p5 | `GET /v1/messages/{message_id}` |  |
| `get_messaging_experiment` | `messages.getMessagingExperiment` | public | `GET /v1/workspaces/{workspace_id}/messaging-experiments/{experiment_id}` |  |
| `get_navertalk_message` | `messages.getNavertalkMessage` | public | `GET /v1/workspaces/{workspace_id}/navertalk/messages/{message_id}` |  |
| `get_navertalk_message_group` | `messages.getNavertalkMessageGroup` | public | `GET /v1/workspaces/{workspace_id}/navertalk/message-groups/{group_id}` |  |
| `get_workspace_message_group` | `messages.getWorkspaceMessageGroup` | public | `GET /v1/workspaces/{workspace_id}/message-groups/{reservation_id}` |  |
| `list_group_failed_recipients` | `messages.listGroupFailedRecipients` | public | `GET /v1/workspaces/{workspace_id}/message-groups/{reservation_id}/failed-recipients` |  |
| `list_group_failure_summary` | `messages.listGroupFailureSummary` | public | `GET /v1/workspaces/{workspace_id}/message-groups/{reservation_id}/failure-summary` |  |
| `list_group_message_group_context` | `messages.listGroupMessageGroupContext` | public | `GET /v1/workspaces/{workspace_id}/message-groups/messages/{message_id}/group-context` |  |
| `list_group_rates` | `messages.listGroupRates` | public | `GET /v1/workspaces/{workspace_id}/message-groups/rates` |  |
| `list_kakao_alimtalk_message_groups` | `messages.listKakaoAlimtalkMessageGroups` | public | `GET /v1/workspaces/{workspace_id}/kakao/alimtalk/message-groups` |  |
| `list_kakao_alimtalk_messages` | `messages.listKakaoAlimtalkMessages` | public | `GET /v1/workspaces/{workspace_id}/kakao/alimtalk/messages` |  |
| `list_kakao_brand_message_groups` | `messages.listKakaoBrandMessageGroups` | public | `GET /v1/workspaces/{workspace_id}/kakao/brand-message-groups` |  |
| `list_kakao_brand_message_schedules` | `messages.listKakaoBrandMessageSchedules` | public | `GET /v1/workspaces/{workspace_id}/kakao/brand-message-schedules` |  |
| `list_kakao_brand_messages` | `messages.listKakaoBrandMessages` | public | `GET /v1/workspaces/{workspace_id}/kakao/brand-messages` |  |
| `list_kakao_brand_template_fallback` | `messages.listKakaoBrandTemplateFallback` | public | `GET /v1/workspaces/{workspace_id}/kakao/brand-templates/{template_id}/fallback` |  |
| `list_messages` | `messages.listMessages` | p5 | `GET /v1/messages` |  |
| `list_messaging_experiments` | `messages.listMessagingExperiments` | public | `GET /v1/workspaces/{workspace_id}/messaging-experiments` |  |
| `list_navertalk_message_groups` | `messages.listNavertalkMessageGroups` | public | `GET /v1/workspaces/{workspace_id}/navertalk/message-groups` |  |
| `list_navertalk_messages` | `messages.listNavertalkMessages` | public | `GET /v1/workspaces/{workspace_id}/navertalk/messages` |  |
| `list_rcs_schedule_groups` | `messages.listRcsScheduleGroups` | public | `GET /v1/workspaces/{workspace_id}/rcs/schedule-groups` |  |
| `list_rcs_schedules` | `messages.listRcsSchedules` | public | `GET /v1/workspaces/{workspace_id}/rcs/schedules` |  |
| `list_short_link_metrics` | `messages.listShortLinkMetrics` | public | `GET /v1/messages/short-link-metrics` |  |
| `list_workspace_message_groups` | `messages.listWorkspaceMessageGroups` | public | `GET /v1/workspaces/{workspace_id}/message-groups` |  |
| `message_metrics` | `messages.messageMetrics` | p5 | `GET /v1/messages/metrics` |  |
| `pause_kakao_broadcast` | `messages.pauseKakaoBroadcast` | public | `POST /v1/workspaces/{workspace_id}/kakao/broadcasts/{broadcast_id}/pause` | 202 pending |
| `preview` | `messages.preview` | p5 | `POST /v1/messages/preview` |  |
| `reschedule_kakao_brand_message` | `messages.rescheduleKakaoBrandMessage` | public | `POST /v1/workspaces/{workspace_id}/kakao/brand-messages/{message_id}/reschedule` | idempotency key, 202 pending |
| `reschedule_kakao_brand_message_group` | `messages.rescheduleKakaoBrandMessageGroup` | public | `POST /v1/workspaces/{workspace_id}/kakao/brand-message-groups/{group_id}/reschedule` | idempotency key, 202 pending |
| `reschedule_rcs_message` | `messages.rescheduleRcsMessage` | public | `POST /v1/workspaces/{workspace_id}/rcs/messages/{message_id}/reschedule` | idempotency key, 202 pending |
| `reschedule_rcs_message_group` | `messages.rescheduleRcsMessageGroup` | public | `POST /v1/workspaces/{workspace_id}/rcs/message-groups/{group_id}/reschedule` | idempotency key, 202 pending |
| `resend_group` | `messages.resendGroup` | public | `POST /v1/workspaces/{workspace_id}/message-groups/{source_group_id}/resend` | idempotency key, 202 pending |
| `resend_source_group` | `messages.resendSourceGroup` | public | `GET /v1/workspaces/{workspace_id}/message-groups/{source_group_id}/resend-source` |  |
| `resume_kakao_broadcast` | `messages.resumeKakaoBroadcast` | public | `POST /v1/workspaces/{workspace_id}/kakao/broadcasts/{broadcast_id}/resume` | 202 pending |
| `search_messages` | `messages.searchMessages` | p5 | `GET /v1/messages/search` |  |
| `send` | `messages.send` | p5 | `POST /v1/messages` | idempotency key, 202 pending |
| `summarize_messages` | `messages.summarizeMessages` | p5 | `GET /v1/messages/summary` |  |
| `push_batch` | `push.batch` | public | `POST /v1/push/batch` | optional idempotency key |
| `push_cancel` | `push.cancel` | public | `POST /v1/push/{id}/cancel` | optional idempotency key |
| `push_get` | `push.get` | public | `GET /v1/push/{id}` |  |
| `push_list` | `push.list` | public | `GET /v1/push` |  |
| `push_send` | `push.send` | public | `POST /v1/push` | optional idempotency key |
| `push_update` | `push.update` | public | `PATCH /v1/push/{id}` | optional idempotency key |
| `push_apps_create` | `pushApps.create` | public | `POST /v1/push/apps` | optional idempotency key |
| `push_apps_get` | `pushApps.get` | public | `GET /v1/push/apps/{id}` |  |
| `push_apps_health` | `pushApps.health` | public | `GET /v1/push/apps/{id}/health` |  |
| `push_apps_list` | `pushApps.list` | public | `GET /v1/push/apps` |  |
| `push_apps_credentials_list` | `pushApps.listCredentials` | public | `GET /v1/push/apps/{id}/credentials` |  |
| `push_apps_remove` | `pushApps.remove` | public | `DELETE /v1/push/apps/{id}` |  |
| `push_apps_credentials_remove` | `pushApps.removeCredential` | public | `DELETE /v1/push/apps/{id}/credentials/{kind}` |  |
| `push_apps_credentials_set` | `pushApps.setCredential` | public | `POST /v1/push/apps/{id}/credentials` | optional idempotency key |
| `push_apps_test` | `pushApps.test` | public | `POST /v1/push/apps/{id}/test` | optional idempotency key |
| `push_apps_update` | `pushApps.update` | public | `PATCH /v1/push/apps/{id}` |  |
| `push_broadcasts_cancel` | `pushBroadcasts.cancel` | public | `POST /v1/push/broadcasts/{id}/cancel` |  |
| `push_broadcasts_create` | `pushBroadcasts.create` | public | `POST /v1/push/broadcasts` | optional idempotency key |
| `push_broadcasts_estimate` | `pushBroadcasts.estimate` | public | `GET /v1/push/broadcasts/{id}/estimate` |  |
| `push_broadcasts_get` | `pushBroadcasts.get` | public | `GET /v1/push/broadcasts/{id}` |  |
| `push_broadcasts_list` | `pushBroadcasts.list` | public | `GET /v1/push/broadcasts` |  |
| `push_broadcasts_recipients` | `pushBroadcasts.recipients` | public | `GET /v1/push/broadcasts/{id}/recipients` |  |
| `push_broadcasts_send` | `pushBroadcasts.send` | public | `POST /v1/push/broadcasts/{id}/send` | optional idempotency key |
| `push_broadcasts_update` | `pushBroadcasts.update` | public | `PATCH /v1/push/broadcasts/{id}` |  |
| `push_devices_list` | `pushDevices.list` | public | `GET /v1/push/devices` |  |
| `push_devices_remove` | `pushDevices.remove` | public | `DELETE /v1/push/devices/{id}` |  |
| `received_emails_get` | `receivedEmails.get` | public | `GET /v1/received-emails/{id}` |  |
| `received_emails_attachments_get` | `receivedEmails.getAttachment` | public | `GET /v1/received-emails/{id}/attachments/{attachment_id}` |  |
| `received_emails_list` | `receivedEmails.list` | public | `GET /v1/received-emails` |  |
| `received_emails_raw` | `receivedEmails.raw` | public | `GET /v1/received-emails/{id}/raw` |  |
| `received_emails_remove` | `receivedEmails.remove` | public | `DELETE /v1/received-emails/{id}` |  |
| `cancel_repeat_plan` | `reservations.cancelRepeatPlan` | public | `POST /v1/workspaces/{workspace_id}/reservation-repeat-plans/{plan_id}/cancel` | idempotency key, 202 pending |
| `cancel_repeat_plan_round` | `reservations.cancelRepeatPlanRound` | public | `POST /v1/workspaces/{workspace_id}/reservation-repeat-plans/{plan_id}/rounds/{ordinal}/cancel` | idempotency key, 202 pending |
| `cancel_reservation` | `reservations.cancelReservation` | public | `POST /v1/workspaces/{workspace_id}/reservations/{reservation_id}/cancel` | idempotency key, 202 pending |
| `cancel_split_group` | `reservations.cancelSplitGroup` | public | `POST /v1/workspaces/{workspace_id}/reservation-split-groups/{group_id}/cancel` | idempotency key, 202 pending |
| `cancel_split_group_batch` | `reservations.cancelSplitGroupBatch` | public | `POST /v1/workspaces/{workspace_id}/reservation-split-groups/{group_id}/batches/{ordinal}/cancel` | idempotency key, 202 pending |
| `create_repeat_plan` | `reservations.createRepeatPlan` | public | `POST /v1/workspaces/{workspace_id}/reservation-repeat-plans` | idempotency key, 202 pending |
| `create_reservation` | `reservations.createReservation` | public | `POST /v1/workspaces/{workspace_id}/reservations` | idempotency key, 202 pending |
| `create_split_group` | `reservations.createSplitGroup` | public | `POST /v1/workspaces/{workspace_id}/reservation-split-groups` | idempotency key, 202 pending |
| `dispatch_now_reservation` | `reservations.dispatchNowReservation` | public | `POST /v1/workspaces/{workspace_id}/reservations/{reservation_id}/dispatch-now` | idempotency key, 202 pending |
| `get_repeat_plan` | `reservations.getRepeatPlan` | public | `GET /v1/workspaces/{workspace_id}/reservation-repeat-plans/{plan_id}` |  |
| `get_reservation` | `reservations.getReservation` | public | `GET /v1/workspaces/{workspace_id}/reservations/{reservation_id}` |  |
| `get_split_group` | `reservations.getSplitGroup` | public | `GET /v1/workspaces/{workspace_id}/reservation-split-groups/{group_id}` |  |
| `list_dashboard` | `reservations.listDashboard` | public | `GET /v1/workspaces/{workspace_id}/reservation-dashboard` |  |
| `list_repeat_plans` | `reservations.listRepeatPlans` | public | `GET /v1/workspaces/{workspace_id}/reservation-repeat-plans` |  |
| `list_reservations` | `reservations.listReservations` | public | `GET /v1/workspaces/{workspace_id}/reservations` |  |
| `list_split_groups` | `reservations.listSplitGroups` | public | `GET /v1/workspaces/{workspace_id}/reservation-split-groups` |  |
| `reschedule_reservation` | `reservations.rescheduleReservation` | public | `POST /v1/workspaces/{workspace_id}/reservations/{reservation_id}/reschedule` | idempotency key, 202 pending |
| `create_sender` | `senders.createSender` | public | `POST /v1/senders` |  |
| `get_ad_identity` | `senders.getAdIdentity` | public | `GET /v1/workspaces/{workspace_id}/ad-identity` |  |
| `get_block_call_opt_out` | `senders.getBlockCallOptOut` | public | `GET /v1/workspaces/{workspace_id}/block-call/opt-out` |  |
| `get_company_registration` | `senders.getCompanyRegistration` | public | `GET /v1/workspaces/{workspace_id}/company-registrations/{company_id}` |  |
| `get_sender` | `senders.getSender` | public | `GET /v1/senders/{sender_id}` |  |
| `get_workspace_sender` | `senders.getWorkspaceSender` | public | `GET /v1/workspaces/{workspace_id}/senders/{sender_id}` |  |
| `list_block_call_assignment` | `senders.listBlockCallAssignment` | public | `GET /v1/workspaces/{workspace_id}/block-call-assignment` |  |
| `list_composer_senders` | `senders.listComposerSenders` | public | `GET /v1/composer-senders` |  |
| `list_history` | `senders.listHistory` | public | `GET /v1/workspaces/{workspace_id}/senders/{sender_id}/history` |  |
| `list_number_limits` | `senders.listNumberLimits` | public | `GET /v1/workspaces/{workspace_id}/sender-number-limits` |  |
| `list_registration` | `senders.listRegistration` | public | `GET /v1/workspaces/{workspace_id}/senders/{sender_id}/registration` |  |
| `list_send_restriction` | `senders.listSendRestriction` | public | `GET /v1/workspaces/{workspace_id}/send-restriction` |  |
| `list_sender_history` | `senders.listSenderHistory` | public | `GET /v1/senders/{sender_id}/history` |  |
| `list_senders` | `senders.listSenders` | public | `GET /v1/senders` |  |
| `list_workspace_senders` | `senders.listWorkspaceSenders` | public | `GET /v1/workspaces/{workspace_id}/senders` |  |
| `suppressions_create` | `suppressions.create` | public | `POST /v1/email-suppressions` | optional idempotency key |
| `create_suppression` | `suppressions.createSuppression` | public | `POST /v1/suppressions` |  |
| `suppressions_list` | `suppressions.list` | public | `GET /v1/email-suppressions` |  |
| `list_suppressions` | `suppressions.listSuppressions` | public | `GET /v1/suppressions` |  |
| `release_suppression` | `suppressions.releaseSuppression` | public | `POST /v1/suppressions/{suppression_id}/release` |  |
| `suppressions_remove` | `suppressions.remove` | public | `DELETE /v1/email-suppressions/{id}` |  |
| `templates_create` | `templates.create` | public | `POST /v1/email-templates` | optional idempotency key |
| `create_kakao_brand_asset` | `templates.createKakaoBrandAsset` | public | `POST /v1/workspaces/{workspace_id}/kakao/brand-assets` |  |
| `create_kakao_brand_template_deletion` | `templates.createKakaoBrandTemplateDeletion` | public | `POST /v1/workspaces/{workspace_id}/kakao/brand-template-deletions` |  |
| `create_kakao_profile_brand_template` | `templates.createKakaoProfileBrandTemplate` | public | `POST /v1/workspaces/{workspace_id}/kakao/profiles/{profile_id}/brand-templates` |  |
| `create_kakao_profile_brand_template_submission` | `templates.createKakaoProfileBrandTemplateSubmission` | public | `POST /v1/workspaces/{workspace_id}/kakao/profiles/{profile_id}/brand-templates/{template_id}/submission` |  |
| `create_kakao_profile_template` | `templates.createKakaoProfileTemplate` | public | `POST /v1/workspaces/{workspace_id}/kakao/profiles/{profile_id}/templates` | idempotency key |
| `create_kakao_profile_template_review` | `templates.createKakaoProfileTemplateReview` | public | `POST /v1/workspaces/{workspace_id}/kakao/profiles/{profile_id}/templates/{template_id}/review` | idempotency key |
| `create_navertalk_template` | `templates.createNavertalkTemplate` | public | `POST /v1/workspaces/{workspace_id}/navertalk/templates` |  |
| `create_rcs_connection_brand_template_file` | `templates.createRcsConnectionBrandTemplateFile` | public | `POST /v1/workspaces/{workspace_id}/rcs/connections/{connection_id}/brands/{brand_id}/template-files` | idempotency key |
| `create_rcs_connection_brand_template_operation` | `templates.createRcsConnectionBrandTemplateOperation` | public | `POST /v1/workspaces/{workspace_id}/rcs/connections/{connection_id}/brands/{brand_id}/template-operations` | idempotency key |
| `create_saved_text` | `templates.createSavedText` | p5 | `POST /v1/workspaces/{workspace_id}/saved-texts` | idempotency key |
| `templates_versions_create` | `templates.createVersion` | public | `POST /v1/email-templates/{id}/versions` | optional idempotency key |
| `delete_kakao_profile_brand_template` | `templates.deleteKakaoProfileBrandTemplate` | public | `DELETE /v1/workspaces/{workspace_id}/kakao/profiles/{profile_id}/brand-templates/{template_id}` |  |
| `delete_kakao_profile_template` | `templates.deleteKakaoProfileTemplate` | public | `DELETE /v1/workspaces/{workspace_id}/kakao/profiles/{profile_id}/templates/{template_id}` | idempotency key |
| `delete_kakao_profile_template_review` | `templates.deleteKakaoProfileTemplateReview` | public | `DELETE /v1/workspaces/{workspace_id}/kakao/profiles/{profile_id}/templates/{template_id}/review` | idempotency key |
| `delete_navertalk_template` | `templates.deleteNavertalkTemplate` | public | `DELETE /v1/workspaces/{workspace_id}/navertalk/templates/{template_id}` |  |
| `delete_rcs_connection_brand_template_file` | `templates.deleteRcsConnectionBrandTemplateFile` | public | `DELETE /v1/workspaces/{workspace_id}/rcs/connections/{connection_id}/brands/{brand_id}/template-files/{file_id}` |  |
| `delete_saved_text` | `templates.deleteSavedText` | p5 | `DELETE /v1/workspaces/{workspace_id}/saved-texts/{saved_text_id}` | idempotency key |
| `templates_get` | `templates.get` | public | `GET /v1/email-templates/{id}` |  |
| `get_kakao_profile_brand_template` | `templates.getKakaoProfileBrandTemplate` | public | `GET /v1/workspaces/{workspace_id}/kakao/profiles/{profile_id}/brand-templates/{template_id}` |  |
| `get_kakao_profile_template` | `templates.getKakaoProfileTemplate` | public | `GET /v1/workspaces/{workspace_id}/kakao/profiles/{profile_id}/templates/{template_id}` |  |
| `get_navertalk_template` | `templates.getNavertalkTemplate` | public | `GET /v1/workspaces/{workspace_id}/navertalk/templates/{template_id}` |  |
| `get_rcs_connection_brand_template` | `templates.getRcsConnectionBrandTemplate` | public | `GET /v1/workspaces/{workspace_id}/rcs/connections/{connection_id}/brands/{brand_id}/templates/{messagebase_id}` |  |
| `get_rcs_connection_brand_template_common_format` | `templates.getRcsConnectionBrandTemplateCommonFormat` | public | `GET /v1/workspaces/{workspace_id}/rcs/connections/{connection_id}/brands/{brand_id}/template-common-formats/{messagebase_id}` |  |
| `get_rcs_connection_brand_template_file` | `templates.getRcsConnectionBrandTemplateFile` | public | `GET /v1/workspaces/{workspace_id}/rcs/connections/{connection_id}/brands/{brand_id}/template-files/{file_id}` |  |
| `get_rcs_connection_brand_template_form` | `templates.getRcsConnectionBrandTemplateForm` | public | `GET /v1/workspaces/{workspace_id}/rcs/connections/{connection_id}/brands/{brand_id}/template-forms/{form_id}` |  |
| `get_rcs_connection_brand_template_operation` | `templates.getRcsConnectionBrandTemplateOperation` | public | `GET /v1/workspaces/{workspace_id}/rcs/connections/{connection_id}/brands/{brand_id}/template-operations/{attempt_id}` |  |
| `get_saved_text` | `templates.getSavedText` | p5 | `GET /v1/workspaces/{workspace_id}/saved-texts/{saved_text_id}` |  |
| `templates_list` | `templates.list` | public | `GET /v1/email-templates` |  |
| `list_kakao_brand_assets` | `templates.listKakaoBrandAssets` | public | `GET /v1/workspaces/{workspace_id}/kakao/brand-assets` |  |
| `list_kakao_profile_brand_templates` | `templates.listKakaoProfileBrandTemplates` | public | `GET /v1/workspaces/{workspace_id}/kakao/profiles/{profile_id}/brand-templates` |  |
| `list_kakao_profile_template_trash` | `templates.listKakaoProfileTemplateTrash` | public | `GET /v1/workspaces/{workspace_id}/kakao/profiles/{profile_id}/templates/trash` |  |
| `list_kakao_profile_templates` | `templates.listKakaoProfileTemplates` | public | `GET /v1/workspaces/{workspace_id}/kakao/profiles/{profile_id}/templates` |  |
| `list_kakao_quick_use_templates` | `templates.listKakaoQuickUseTemplates` | public | `GET /v1/workspaces/{workspace_id}/kakao/quick-use-templates` |  |
| `list_kakao_template_categories` | `templates.listKakaoTemplateCategories` | public | `GET /v1/workspaces/{workspace_id}/kakao/template-categories` |  |
| `list_navertalk_templates` | `templates.listNavertalkTemplates` | public | `GET /v1/workspaces/{workspace_id}/navertalk/templates` |  |
| `list_rcs_connection_brand_template_common_formats` | `templates.listRcsConnectionBrandTemplateCommonFormats` | public | `GET /v1/workspaces/{workspace_id}/rcs/connections/{connection_id}/brands/{brand_id}/template-common-formats` |  |
| `list_rcs_connection_brand_template_form_logo` | `templates.listRcsConnectionBrandTemplateFormLogo` | public | `GET /v1/workspaces/{workspace_id}/rcs/connections/{connection_id}/brands/{brand_id}/template-forms/{form_id}/logo` |  |
| `list_rcs_connection_brand_template_forms` | `templates.listRcsConnectionBrandTemplateForms` | public | `GET /v1/workspaces/{workspace_id}/rcs/connections/{connection_id}/brands/{brand_id}/template-forms` |  |
| `list_rcs_connection_brand_template_operation_lookups` | `templates.listRcsConnectionBrandTemplateOperationLookups` | public | `GET /v1/workspaces/{workspace_id}/rcs/connections/{connection_id}/brands/{brand_id}/template-operation-lookups` | idempotency key |
| `list_rcs_connection_brand_templates` | `templates.listRcsConnectionBrandTemplates` | public | `GET /v1/workspaces/{workspace_id}/rcs/connections/{connection_id}/brands/{brand_id}/templates` |  |
| `list_saved_texts` | `templates.listSavedTexts` | p5 | `GET /v1/workspaces/{workspace_id}/saved-texts` |  |
| `templates_versions_list` | `templates.listVersions` | public | `GET /v1/email-templates/{id}/versions` |  |
| `templates_remove` | `templates.remove` | public | `DELETE /v1/email-templates/{id}` |  |
| `templates_render` | `templates.render` | public | `POST /v1/email-templates/{id}/render` |  |
| `restore_kakao_profile_template` | `templates.restoreKakaoProfileTemplate` | public | `POST /v1/workspaces/{workspace_id}/kakao/profiles/{profile_id}/templates/{template_id}/restore` | idempotency key |
| `set_kakao_profile_brand_template` | `templates.setKakaoProfileBrandTemplate` | public | `PUT /v1/workspaces/{workspace_id}/kakao/profiles/{profile_id}/brand-templates/{template_id}` |  |
| `set_kakao_profile_template` | `templates.setKakaoProfileTemplate` | public | `PUT /v1/workspaces/{workspace_id}/kakao/profiles/{profile_id}/templates/{template_id}` | idempotency key |
| `submit_navertalk_template` | `templates.submitNavertalkTemplate` | public | `POST /v1/workspaces/{workspace_id}/navertalk/templates/{template_id}/submit` |  |
| `sync_kakao_profile_template` | `templates.syncKakaoProfileTemplate` | public | `POST /v1/workspaces/{workspace_id}/kakao/profiles/{profile_id}/templates/{template_id}/sync` |  |
| `sync_navertalk_template` | `templates.syncNavertalkTemplate` | public | `POST /v1/workspaces/{workspace_id}/navertalk/templates/{template_id}/sync` |  |
| `templates_test` | `templates.test` | public | `POST /v1/email-templates/{id}/test` | optional idempotency key |
| `templates_update` | `templates.update` | public | `PATCH /v1/email-templates/{id}` |  |
| `update_navertalk_template` | `templates.updateNavertalkTemplate` | public | `PATCH /v1/workspaces/{workspace_id}/navertalk/templates/{template_id}` |  |
| `update_saved_text` | `templates.updateSavedText` | p5 | `PATCH /v1/workspaces/{workspace_id}/saved-texts/{saved_text_id}` | idempotency key |
| `create_endpoint` | `webhooks.createEndpoint` | public | `POST /v1/workspaces/{workspace_id}/webhook-endpoints` |  |
| `create_replay` | `webhooks.createReplay` | public | `POST /v1/workspaces/{workspace_id}/webhook-endpoints/{endpoint_id}/replays` |  |
| `delete_endpoint` | `webhooks.deleteEndpoint` | public | `DELETE /v1/workspaces/{workspace_id}/webhook-endpoints/{endpoint_id}` |  |
| `get_event_delivery` | `webhooks.getEventDelivery` | public | `GET /v1/workspaces/{workspace_id}/webhook-endpoints/{endpoint_id}/deliveries/{event_id}` |  |
| `list_email_deliveries` | `webhooks.listEmailDeliveries` | public | `GET /v1/workspaces/{workspace_id}/webhook-deliveries` |  |
| `list_endpoint_deliveries` | `webhooks.listEndpointDeliveries` | public | `GET /v1/workspaces/{workspace_id}/webhook-endpoints/{endpoint_id}/deliveries` |  |
| `list_endpoints` | `webhooks.listEndpoints` | public | `GET /v1/workspaces/{workspace_id}/webhook-endpoints` |  |
| `list_replays` | `webhooks.listReplays` | public | `GET /v1/workspaces/{workspace_id}/webhook-endpoints/{endpoint_id}/replays` |  |
| `preview_replay` | `webhooks.previewReplay` | public | `POST /v1/workspaces/{workspace_id}/webhook-endpoints/{endpoint_id}/replays/preview` |  |
| `rotate_secret_endpoint` | `webhooks.rotateSecretEndpoint` | public | `POST /v1/workspaces/{workspace_id}/webhook-endpoints/{endpoint_id}/rotate-secret` |  |
| `test_endpoint` | `webhooks.testEndpoint` | public | `POST /v1/workspaces/{workspace_id}/webhook-endpoints/{endpoint_id}/test` |  |
| `update_endpoint` | `webhooks.updateEndpoint` | public | `PATCH /v1/workspaces/{workspace_id}/webhook-endpoints/{endpoint_id}` |  |

## Semantics

Semantics match the other Messagio SDKs and are pinned by the shared conformance vectors:

- Operations that require an `Idempotency-Key` take a caller-supplied key (1-128 visible
  ASCII); the email writes take an optional one (1-256, a generated UUID v4 when `None`), and a
  failure reports the key it sent. The client retries only the calls the contract marks safe and never follows redirects (a 3xx is a `Protocol` error
  with code `redirect` and its status).
- Origins are explicit and separate (public, P5, CRM ingest). HTTPS, or HTTP only for
  `localhost`, `127.0.0.1` and `[::1]`; no credentials, path, query or fragment. Every path value
  (including the bound workspace) is one segment with every byte outside `A-Z a-z 0-9 - . _ ~`
  percent-encoded; empty, `.` and `..` are refused, so a value cannot change the URL.
- Request bodies are canonical JSON (case-colliding member names are refused) within the
  operation's byte limit. Answers are capped per operation (4 MiB unless the contract states
  its own, while reading), parsed strictly (duplicate members `duplicate_key`, nesting beyond the
  operation's depth, 64 unless it states one, `depth_exceeded`, too many values `token_limit`, trailing data) and decoded
  into the typed model; a `Content-Encoding` or an answer echoing the credential is refused.
- 10 s connect timeout and 30 s overall deadline by default (`ApiClientBuilder::timeouts`,
  `Client::with_timeouts`). Dropping a pending future cancels the request.
- Requests send `Accept`, `Cache-Control: no-store` and `User-Agent: msgmcp-sdk-rust/0.1.0`.

## Layout

`src/runtime/` is the hand-written core: origins and timeouts, the `ApiClient` and its
pluggable exchange, the per-operation call (bounds, no-redirect, bearer and idempotency
headers, path escaping, canonical JSON, strict decode), sanitized errors, webhook verification,
CRM ingest and identity tokens. `src/generated/` is the contract-generated layer (operations,
models, blocking delegations and the conformance dispatch table); it calls only the core.
`src/ops/` is the curated façade over the generated operations.

## Errors

`messagio::Error` has a closed `kind()` (`Validation`, `Http`, `Network`, `Protocol`), the HTTP
`status()`, a `code()`, `envelope()` (`p1` flat `{code,message}`, `p2` nested
`{"error":{code,...}}`, `error_string` `{"error":"code",...}`), `retry_after()` from
`Retry-After` and, when the server stated one, `request_id()` (falling back to `X-Request-Id`).
A refusal code is kept when it is a bounded lowercase token (the contract's vocabulary, such as
`send_auth_required`, `post_approval_rate_limited`, `content_held`, `foreign_access_denied`,
`webhook_endpoint_duplicate`); prose collapses to `http_error`. `send_auth()` carries the reason,
sender and bulk flag of `send_auth_required`; `approval()` carries the approval id and expiry of
a held send (202 `post_approval_pending`). No error carries upstream text, a URL, request data
or the key, and `Debug` of clients and compositions is redacted.

## CRM ingest and identity tokens

```rust
use messagio::crm::{CrmIngest, Track};

let crm = CrmIngest::new(ingest_origin, event_key)?;            // msk_ev_<id>.<secret>
let sent = crm.track(Track::new("order.completed", "user-42")).await?;
// Persist sent.event_id if the event may be resent; a resend is counted as duplicate.
let token = messagio::sign_identity_token("user-42", workspace_id, ttl, identity_secret, kid)?;
```

Items are checked locally in the contract's precedence order (a refused single call is a
`Validation` error whose `code()` is the contract code); event ids and timestamps are minted
when absent and returned. `batch` cuts requests at 500 items / 512 KB, maps refusals to caller
indexes and, on a request-level failure, stops and returns the remaining indexes as `unsent`
with the error. Retries are off by default; `CrmIngest::with_retries(origin, key, n)` (0-10)
retries 429, 5xx and network failures with the contract backoff, which is safe because ingest
deduplicates on event id. Both pass the shared CRM test vectors. The generated
`ApiClient` also exposes the raw ingest operations (`track`, `identify`, `batch`,
`create_client_batch`) without local item checks or retries.

## Webhook signatures

```rust
// raw_body is the request body exactly as received, never re-serialised JSON.
let authentic = messagio::webhook::verify(raw_body, signature_header, timestamp_header, secret)?;
```

`<Msgmcp-Timestamp>.<raw body>` is HMAC-SHA256 keyed by the UTF-8 bytes of the whole `whsec_`
secret; any matching `v1=` entry is accepted and other versions are ignored. Anything that came
with the request answers `Ok(false)` (missing, oversized or malformed headers, a timestamp more
than 300 s away, a mismatch); only a malformed secret is a `Validation` error. `verify_at`
takes an explicit tolerance and instant. The comparison is constant-time.

## License

Apache License 2.0; see `LICENSE`. Copyright 2026 주식회사 메시지오 (Messagio Inc.).
