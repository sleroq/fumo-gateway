## V1 requirements

**Goal:** A small LLM gateway that centralizes subscription credentials, outbound connections

### Supported upstreams

- **ChatGPT subscriptions:** web-only SIWC browser login with dynamic client registration, automatic token refresh.
- **OpenCode Go and Zen:** API-key authentication, configured as separate upstreams.
- Initially **one upstream credential per provider**; no account pooling or automatic failover.

### Request handling

- Expose each model through its **native protocol**: Responses, Chat Completions
- Support HTTP streaming and non-streaming requests.
- Preserve tools, reasoning, images, and session identity supported by the native protocol.

### Configuration and access

- Declarative configuration and nix support.
- Namespaced model routing without a gateway-maintained allowlist; aggregate provider discovery through authenticated `/v1/models` with lazy in-memory caching.
- Secrets supplied separately from configuration.
- Configuration changes take effect on restart; OAuth credentials and ephemeral discovery caches are the only mutable provider state.
- Multiple labeled inference client keys and a separate admin bearer key.
- **Done:** HTTP CONNECT and SOCKS5 proxy support via `proxy_env`, applied to gateway-originated inference, model discovery, and SIWC code exchange and refresh.

### Observability

- Prometheus metrics for requests, failures, latency, time to first token, and reported token/cache usage, labeled by client, upstream, and model.
- Subscription quota and reset metrics where available.
- Structured diagnostic logs; no prompt/response-content logging or secret exposure.

### Maintainability

- Keep provider-specific behavior isolated.
- Prefer transparent forwarding; use a maintained dependency when substantial compatibility logic is necessary.
- Avoid defencive patterns and verifying stuff already checked by provider or unnecessary to be correct for operation / out of the gateway's responsibilities

### Explicitly out of scope

Universal protocol translation, automatic model-family guessing, cross-provider fallback, provider-hosted tools other than legacy Codex image generation.

**Acceptance:** Pi agent can complete multi-turn tool-using sessions through Codex and the supported Go/Zen protocols, including through an outbound proxy, with working refresh, cancellation, and metrics.

## References for implementation

- ChatGPT auth and sse streaming - https://github.com/router-for-me/CLIProxyAPI
- Opencode Go - https://github.com/massiveits/opencode-go-cliproxyapi

## Current limitations

- Prometheus exports request, failure and reported usage counters. Latency, time to first token and subscription quota metrics are not implemented yet.
- Outbound proxies use local destination DNS resolution; remote DNS (`socks5h`) and HTTPS-to-proxy are unsupported. Browser login navigation is not routed through the gateway proxy.
- Model catalogs are unfiltered and do not assign protocols; clients select the native API. Anthropic Messages and Google-native protocols are not supported.
- WebSockets would be cool to have for codex but it's probably very complex

## Post V1 Features

### Check subscription usage

Store usage in memory and refresh regularly. Stop refreshing when no requests are coming.

Report usage of each subscription for every provider that supports checking the usage in prometheus metrics and HTTP endoint

For providers like opencode zen we can just report the balance or whatever we have access to. This should not be required.

### Multiple sessions of same provider

Consuming subscriptions in order

### Access control for different keys

- control what providers can key access
- control what is the weekly / monthly allowed usage is for specific key in %
