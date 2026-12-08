# Provider account-state source audit

This inventory prevents a successful arbitrary JSON response from being mistaken
for quota or billing data. Fixed provider endpoints are transport configuration;
model identities and allowance amounts are never bundled here.

Legend:

- **Quota**: subscription allowance with provider-reported utilization/reset.
- **PAYG**: monetary balance, observed spend, or a spending budget.
- **Headers**: operational rate limits captured from inference responses; these
  are not subscription quota or PAYG billing.
- **Unavailable**: the configured inference credential cannot retrieve a
  defensible account-state source.

| Provider / method (region) | Subscription quota source | PAYG source | Status / credential boundary |
|---|---|---|---|
| `alibaba` / `api_key` | — | — | Unavailable; no verified account endpoint for the inference key. |
| `alibaba` / `coding_plan` | Dashboard only in reviewed docs | — | Unavailable; no verified key-authenticated usage response. |
| `amazon_bedrock` | — | AWS billing/quotas use AWS control-plane credentials | Unavailable to the current configured inference bundle; do not treat a custom URL as typed billing. |
| `claude` / `api_key` | — | Admin cost report requires an Anthropic Admin API key | Unavailable to an ordinary inference key. |
| `claude` / `direct` | Anthropic `/api/oauth/usage` subscription windows | Optional `extra_usage` overage budget | Implemented in `claude/direct/quota.rs` with Claude OAuth; not an Admin cost report. |
| `google` / `antigravity_signin` | `fetchAvailableModels.models[*].quotaInfo` | Credit overages need a separately verified response | Model allowance implemented; PAYG unavailable. |
| `arcee` | — | — | Unavailable; no verified key-authenticated account source. |
| `azure_openai_responses` | Azure quota is control-plane data | Azure Cost Management uses Azure identity/RBAC | Unavailable to the deployment API key. |
| `cerebras` | Rate-limit headers only | — | Account quota unavailable; operational limits belong to header capture. |
| `cloudflare_ai_gateway` | — | Billable Usage API requires a typed Cloudflare account query | Pending exact response/permission fixture; unavailable rather than accepting arbitrary `quota_url`. |
| `cloudflare_workers_ai` | Published service limits are not account usage | Billable Usage API requires account-scoped parsing | Pending typed Billable Usage integration. |
| `custom` | — | — | Unavailable unless a future explicit normalized-accounting protocol is configured. |
| `deepinfra` | — | — | Unavailable; no verified source for the inference key. |
| `deepseek` | — | Official `GET api.deepseek.com/user/balance` | Implemented in `deepseek/payg.rs`; available/granted/topped-up balances remain distinct. |
| `fireworks` | — | Official `GET /v1/accounts` then `GET /v1/accounts/{account_id}/quotas/monthly-spend-usd` | Implemented only when the key resolves to exactly one account. Only the monthly spend quota becomes a PAYG budget. |
| `google` / `gemini_signin` | Code Assist `retrieveUserQuota.buckets` | — | Implemented in `google/gemini_signin/quota.rs`. |
| `github_copilot` / `signin` | `GET api.github.com/copilot_internal/user` quota snapshots | — | Implemented in `github_copilot/quota.rs`. Organization billing reports require different permissions and are not mixed in. |
| `gmi` | — | — | Unavailable; no verified account source. |
| `google` / `api_key` | Google Cloud quota/billing is not exposed by a Gemini API key | — | Unavailable to API-key authentication. |
| `google` / `vertex` | Cloud quota APIs require Google control-plane permissions | Cloud Billing requires billing-account IAM | Unavailable to the configured inference token contract. |
| `groq` | Rate-limit headers only | — | Account quota unavailable; operational limits belong to header capture. |
| `huggingface` | — | Bearer-authenticated Hub billing usage endpoints are documented, but their current OpenAPI schema covers Endpoints/Spaces rather than Inference Providers | Unavailable for this inference adapter; do not present unrelated Hub compute spend. |
| `kilocode` | — | `GET api.kilo.ai/api/profile/balance` used by Kilo provider integrations | Implemented narrowly in `kilocode/payg.rs`; endpoint is not in the public gateway reference. |
| `moonshotai` / `kimi_coding` | `GET api.kimi.com/coding/v1/usages` | — | Implemented in `moonshotai/kimi_coding/quota.rs`; weekly and provider-described rolling windows. |
| `meta_ai` | — | — | Unavailable; no verified account source. |
| `minimax` / `api_key` (global) | Official `GET www.minimax.io/v1/token_plan/remains` | — | Implemented in `minimax/quota.rs`; misnamed remaining counters handled from captured fixtures. |
| `minimax` / `api_key` (cn) | Official regional Token Plan remains endpoint | — | Uses shared MiniMax parser; regional keys are not probed across hosts. |
| `mistral` | Subscription/Admin usage requires an Admin API key | Spend/rate endpoints require an Admin API key | Unavailable to the ordinary workspace inference key. |
| `moonshotai` / `api_key` (global) | — | Official `/v1/users/me/balance` | Implemented as USD PAYG in `moonshotai/payg.rs`. |
| `moonshotai` / `api_key` (cn) | — | Official `/v1/users/me/balance` | Implemented as CNY PAYG with cash/voucher split. |
| `novita` | — | Official `/openapi/v1/billing/balance/detail` | Implemented in `novita/payg.rs`; documented 0.0001 USD units converted. |
| `nvidia` | Published trial limits are not account state | — | Unavailable; no verified key-authenticated account source. |
| `ollama_cloud` | — | — | Unavailable; no verified API-key account source. |
| `openai` / `api_key` | — | Organization costs require an Admin API key | Unavailable to a project inference key. |
| `openai` / `codex_signin` | ChatGPT `/backend-api/wham/usage` dynamic windows | Optional purchased `credits.balance` from the same response | Implemented in `openai/codex_signin/quota.rs`; quota and PAYG are emitted separately. |
| `opencode-free` | — | — | Unavailable; API-key-authenticated free catalog only. |
| `opencode-go` | `GET opencode.ai/zen/go/v1/usage` | Zen fallback balance is not key-exposed | Subscription windows implemented in `opencode/go/quota.rs`; PAYG unavailable. |
| `opencode-zen` | — | Console balance is not exposed to the API key | Unavailable; no browser scraping. |
| `openrouter` | — | Official `GET openrouter.ai/api/v1/key` spend and key budget | Implemented in `openrouter/payg.rs`; no account balance is invented from key limits. |
| `alibaba` / `qwen_signin` | — | — | Unavailable; reviewed OAuth/catalog sources do not expose quota. |
| `alibaba` / `token_plan` (intl) | Plan dashboard documents windows | — | Unavailable; no verified key-authenticated quota response. |
| `alibaba` / `token_plan` (cn) | Plan dashboard documents windows | — | Unavailable; no verified regional response fixture. |
| `radius` | — | — | Unavailable; configured account metadata does not define billing semantics. |
| `stepfun_plan` | Step Plan endpoint is distinct from PAYG | — | Subscription usage unavailable pending a verified Step Plan quota endpoint. |
| `stepfun_payg_cn` | — | Official `GET api.stepfun.com/v1/accounts` | Implemented in `stepfun/payg.rs`; prepaid/postpaid label plus cash/voucher fields. |
| `together` | — | Prepaid billing is documented, but no verified API-key balance response | Unavailable; dashboard URL is not an API. |
| `upstage` | — | — | Unavailable; no verified account source. |
| `vercel_ai_gateway` | — | Gateway budgets exist, but no verified bearer-key account response | Unavailable pending official endpoint fixture. |
| `xai` / `api_key` | — | `GET api.x.ai/v1/billing/credits` observed with inference keys | Implemented narrowly in `xai/payg.rs`; documented Management API is deliberately not called with an inference key. |
| `xai` / `subscription` | SuperGrok transport/account behavior differs from xAI API billing | — | Unavailable pending current Grok Build usage fixture. |
| `xiaomi` / `api_key` | — | — | Unavailable; no verified PAYG account endpoint. |
| `xiaomi` / `token_plan` (ams, cn, sgp) | Token Plan dashboard exposes quota | — | Unavailable; no verified key-authenticated quota wire format. |
| `zai` / `api_key` | Coding Plan quota does not describe this PAYG route | No public balance endpoint found | Both unavailable; avoids showing unrelated Coding Plan allowance for PAYG calls. |
| `zai` / `coding_plan` (global) | `GET api.z.ai/api/monitor/usage/quota/limit` | — | Implemented in `zai/coding_plan/quota.rs`; raw Authorization and old/new plan fixtures. |
| `zai` / `coding_plan` (cn) | Regional monitor endpoint | — | Uses the same verified Z.AI parser against `open.bigmodel.cn`. |

## Review rule

A provider moves from **Unavailable** only when the implementation includes:

1. an endpoint accepted by the actual stored credential;
2. a documented or captured response fixture;
3. provider-local validation and normalization tests;
4. explicit classification as subscription quota, PAYG, or operational headers;
5. no bundled model IDs, fabricated limits, or dashboard scraping.

## Primary and response-shape references

- DeepSeek balance: <https://api-docs.deepseek.com/api/get-user-balance>
- Moonshot/Kimi Open Platform balance: <https://platform.kimi.com/docs/api/balance>
- MiniMax Token Plan usage: <https://platform.minimax.io/docs/token-plan/faq>
- MiniMax CN Token Plan usage: <https://platform.minimaxi.com/docs/token-plan/faq>
- OpenRouter current-key spend/limit: <https://openrouter.ai/docs/api/api-reference/api-keys/get-current-key>
- Novita balance and documented units: <https://novita.ai/docs/api-reference/basic-get-user-balance>
- StepFun account balance: <https://platform.stepfun.com/docs/zh/api-reference/accounts/get>
- Fireworks account and quota APIs: <https://docs.fireworks.ai/api-reference/list-accounts> and <https://docs.fireworks.ai/api-reference/list-quotas>
- Fireworks monthly spend semantics: <https://docs.fireworks.ai/guides/quotas_usage/account-quotas>
- xAI documented Management billing boundary: <https://docs.x.ai/developers/rest-api-reference/management/billing>
- Gemini Code Assist bucket types: Gemini CLI `packages/core/src/code_assist/types.ts`
Claude subscription OAuth is retired. Existing account credentials and history remain stored; new connections use Anthropic API or Claude Agent SDK with an API key.
- Codex WHAM usage captured shape: <https://github.com/gubasso/codex-session/blob/develop/docs/wham-usage-api-spec.md>
- Kimi Coding usage captured shape: <https://github.com/steipete/CodexBar/blob/main/docs/kimi.md>
- Antigravity model quota shape: <https://github.com/luisleineweber/usagebar-fork-archive/blob/main/docs/providers/antigravity.md>
- Z.AI old/new quota fixtures: <https://github.com/robinebers/openusage/issues/1104>
- OpenCode Go key-authenticated usage shape: <https://github.com/markzhang12345/dsh-opencode-go-usage>

Undocumented sources are intentionally identified as such in their adapter
modules. They fail closed to `Unavailable` when their validated shape drifts.
