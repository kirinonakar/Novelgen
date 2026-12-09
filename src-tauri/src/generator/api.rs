use super::text::clean_thought_tags;
use crate::prompt_templates::{render_template, PromptTemplates};
use reqwest::{Client, RequestBuilder};
use serde::Deserialize;
use serde_json::{json, Value};
use std::fmt;
use std::sync::LazyLock;
use std::time::Duration;
use uuid::Uuid;

const OPENCODE_GO_PROVIDER: &str = "OpenCode Go";
const OPENCODE_ZEN_PROVIDER: &str = "Zen";
const OPENCODE_SESSION_HEADER: &str = "x-opencode-session";
const OPENCODE_USER_AGENT: &str = concat!("NovelGen/", env!("CARGO_PKG_VERSION"));

// OpenCode uses these values to keep requests from one NovelGen run on the same
// provider for prompt-cache reuse. Process-scoped IDs match the lifetime of the
// app's current session and are regenerated when the app is restarted.
static OPENCODE_GO_SESSION_ID: LazyLock<String> =
    LazyLock::new(|| format!("novelgen-{}", Uuid::new_v4()));
static OPENCODE_ZEN_SESSION_ID: LazyLock<String> =
    LazyLock::new(|| format!("novelgen-{}", Uuid::new_v4()));

fn opencode_session_id(provider: &str, api_base: &str) -> Option<&'static str> {
    let normalized_base = api_base.to_ascii_lowercase();
    if provider.trim().eq_ignore_ascii_case(OPENCODE_GO_PROVIDER)
        || normalized_base.contains("opencode.ai/zen/go")
    {
        return Some(OPENCODE_GO_SESSION_ID.as_str());
    }

    if provider.trim().eq_ignore_ascii_case(OPENCODE_ZEN_PROVIDER)
        || normalized_base.contains("opencode.ai/zen")
    {
        return Some(OPENCODE_ZEN_SESSION_ID.as_str());
    }

    None
}

pub(crate) fn attach_opencode_headers(
    request: RequestBuilder,
    provider: &str,
    api_base: &str,
) -> RequestBuilder {
    let Some(session_id) = opencode_session_id(provider, api_base) else {
        return request;
    };

    request
        .header(OPENCODE_SESSION_HEADER, session_id)
        .header(reqwest::header::USER_AGENT, OPENCODE_USER_AGENT)
}

static CHAT_CLIENT: LazyLock<Client> = LazyLock::new(|| {
    Client::builder()
        .timeout(Duration::from_secs(180))
        .build()
        .expect("failed to build shared chat completion client")
});

fn finish_reason(response_json: &Value) -> Option<String> {
    response_json["choices"][0]["finish_reason"]
        .as_str()
        .or_else(|| response_json["choices"][0]["finishReason"].as_str())
        .map(|reason| reason.trim().to_string())
        .filter(|reason| !reason.is_empty())
}

fn is_successful_finish_reason(reason: &str) -> bool {
    matches!(
        reason.trim().to_ascii_lowercase().as_str(),
        "stop" | "end_turn"
    )
}

#[derive(Debug)]
pub(crate) enum CompletionError {
    OutputLimit(String),
    RequestTokenLimit(String),
    Other(String),
}

impl fmt::Display for CompletionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let message = match self {
            Self::OutputLimit(message)
            | Self::RequestTokenLimit(message)
            | Self::Other(message) => message,
        };
        f.write_str(message)
    }
}

fn finish_reason_error(context: &str, response_json: &Value) -> Option<CompletionError> {
    let reason = finish_reason(response_json)?;
    if is_successful_finish_reason(&reason) {
        return None;
    }

    let normalized = reason.to_ascii_lowercase();
    if normalized.contains("length")
        || normalized.contains("max_tokens")
        || normalized == "max_output_tokens"
    {
        return Some(CompletionError::OutputLimit(format!(
            "{} reached an output or context limit (finish_reason: {}). Check the request token budget and the model/provider limits before retrying.",
            context, reason
        )));
    }

    Some(CompletionError::Other(format!(
        "{} stopped before completion (finish_reason: {}). Retry before continuing.",
        context, reason
    )))
}

fn chat_api_error(status: reqwest::StatusCode, response: &Value) -> CompletionError {
    let message = response["error"]["message"]
        .as_str()
        .or_else(|| response["message"].as_str())
        .unwrap_or("Unknown API error (Check API key or parameters)");
    let error = format!("API Error ({}): {}", status, message);
    let code = response["error"]["code"].as_str().unwrap_or_default();
    let message = message.to_ascii_lowercase();
    if matches!(code, "context_length_exceeded" | "max_tokens_exceeded")
        || (matches!(status.as_u16(), 400 | 422)
            && (message.contains("maximum context length")
                || message.contains("context length exceeded")
                || message.contains("exceeds the context")
                || message.contains("context window")
                || message.contains("prompt is too long")
                || message.contains("input is too long")
                || (["max_tokens", "max_completion_tokens", "max_output_tokens"]
                    .iter()
                    .any(|name| message.contains(name))
                    && ["maximum", "must be", "out of range", "exceeds", "less than"]
                        .iter()
                        .any(|limit| message.contains(limit)))))
    {
        return CompletionError::RequestTokenLimit(error);
    }
    CompletionError::Other(error)
}

#[derive(Deserialize)]
pub struct ModelList {
    pub data: Vec<ModelData>,
}

#[derive(Deserialize, Clone)]
pub struct ModelData {
    pub id: String,
    pub architecture: Option<ModelArchitecture>,
}

#[derive(Deserialize, Clone)]
pub struct ModelArchitecture {
    pub output_modalities: Option<Vec<String>>,
}

impl ModelList {
    fn model_names(self, provider: &str) -> Vec<String> {
        let mut models: Vec<String> = self
            .data
            .into_iter()
            .filter(|model| {
                !provider.trim().eq_ignore_ascii_case("OpenRouter")
                    || model
                        .architecture
                        .as_ref()
                        .and_then(|architecture| architecture.output_modalities.as_ref())
                        .map_or(true, |modalities| {
                            modalities.iter().any(|mode| mode == "text")
                        })
            })
            .map(|model| model.id)
            .collect();
        models.sort();
        models.dedup();
        models
    }
}

pub const LM_STUDIO_MODELS: &[&str] = &[
    "unsloth/gemma-4-31b-it",
    "unsloth/gemma-4-26b-a4b-it",
    "qwen/qwen3.5-35b-a3b",
    "qwen3.5-27b",
];

pub const GOOGLE_MODELS: &[&str] = &[
    "gemini-flash-lite-latest",
    "gemini-flash-latest",
    "gemini-pro-latest",
    "gemma-4-26b-a4b-it",
    "gemma-4-31b-it",
];

pub const OPENCODE_GO_MODELS: &[&str] = &[
    "glm-5.2",
    "glm-5.1",
    "kimi-k2.7-code",
    "kimi-k2.6",
    "mimo-v2.5",
    "mimo-v2.5-pro",
    "minimax-m3",
    "minimax-m2.7",
    "qwen3.7-max",
    "qwen3.7-plus",
    "qwen3.6-plus",
    "deepseek-v4-pro",
    "deepseek-v4-flash",
];

pub const ZEN_MODELS: &[&str] = &[
    "glm-5.2",
    "glm-5.1",
    "kimi-k2.7-code",
    "kimi-k2.6",
    "mimo-v2.5",
    "mimo-v2.5-pro",
    "minimax-m3",
    "minimax-m2.7",
    "qwen3.7-max",
    "qwen3.7-plus",
    "qwen3.6-plus",
    "deepseek-v4-pro",
    "deepseek-v4-flash",
];

pub const CEREBRAS_MODELS: &[&str] = &[
    "gemma-4-31b",
    "gpt-oss-120b",
    "qwen-3.8-27b",
    "zai-glm-4.7",
    "zai-glm-5.3-flash",
    "kimi-k3",
    "kimi-k3.1-pro",
];

/// Maps saved/UI values to canonical levels. "disable"/"disabled" are legacy
/// values kept for existing saved settings.
fn normalize_thinking_level(level: &str) -> Option<&'static str> {
    match level.trim().to_ascii_lowercase().as_str() {
        "none" | "disable" | "disabled" => Some("none"),
        "minimal" => Some("minimal"),
        "low" => Some("low"),
        "medium" => Some("medium"),
        "high" => Some("high"),
        "xhigh" => Some("xhigh"),
        "max" => Some("max"),
        _ => None,
    }
}

fn set_reasoning_effort(body_map: &mut serde_json::Map<String, Value>, level: &str) {
    if matches!(
        level,
        "none" | "minimal" | "low" | "medium" | "high" | "xhigh" | "max"
    ) {
        body_map.insert("reasoning_effort".to_string(), json!(level));
    }
}

fn set_mapped_reasoning_effort(
    body_map: &mut serde_json::Map<String, Value>,
    provider: &str,
    model_name: &str,
    requested: &str,
    effort: &str,
) {
    if requested != effort {
        println!(
            "[Backend] Thinking level {:?} is not supported by {} ({}); using {:?}.",
            requested, provider, model_name, effort
        );
    }
    body_map.insert("reasoning_effort".to_string(), json!(effort));
}

fn apply_openrouter_thinking_level(body_map: &mut serde_json::Map<String, Value>, level: &str) {
    match level {
        "none" => {
            body_map.insert("reasoning".to_string(), json!({ "enabled": false }));
        }
        "minimal" | "low" | "medium" | "high" | "xhigh" | "max" => {
            body_map.insert("reasoning".to_string(), json!({ "effort": level }));
        }
        _ => {}
    }
}

/// Google's OpenAI-compatible endpoint does not accept the generic `thinking`
/// field and only supports a model-specific subset of `reasoning_effort`
/// values. Gemma 4 models reject the budget-based parameters entirely and only
/// expose thinking as `thinking_level` `minimal` (off) or `high` (on).
fn apply_google_thinking_level(
    body_map: &mut serde_json::Map<String, Value>,
    model_name: &str,
    level: &str,
) {
    let model = model_name.trim().to_ascii_lowercase();
    if model.contains("gemma") {
        let thinking_level = match level {
            "none" | "minimal" | "low" => "minimal",
            "medium" | "high" | "xhigh" | "max" => "high",
            _ => return,
        };
        body_map.insert(
            "extra_body".to_string(),
            json!({ "google": { "thinking_config": { "thinking_level": thinking_level } } }),
        );
        return;
    }

    // Gemini 2.5 Flash is the only family that can turn thinking off.
    if level == "none" && model.contains("2.5") && model.contains("flash") {
        set_mapped_reasoning_effort(body_map, "Google", model_name, level, "none");
        return;
    }

    let is_gemini_3_pro = model.contains("gemini-3-pro");
    let effort = match level {
        // Gemini 2.5 Flash is handled above. For models that cannot disable
        // reasoning, use the lowest level the model actually supports.
        "none" => match google_minimal_support(&model) {
            Some(true) => "minimal",
            _ => "low",
        },
        "minimal" => match google_minimal_support(&model) {
            Some(false) => "low",
            _ => "minimal",
        },
        // Gemini 3 Pro (not 3.1 Pro) accepts `low` and `high`, but not
        // `medium`.
        "medium" if is_gemini_3_pro => "high",
        "low" | "medium" | "high" => level,
        // Preserve `xhigh` for models that declare it and for unknown/latest
        // aliases. Clamping an alias to `high` silently weakens the request
        // when it resolves to a model that supports `xhigh`.
        "xhigh" => match google_xhigh_support(&model) {
            Some(false) => "high",
            _ => "xhigh",
        },
        // Google does not expose `max`; use its highest supported level.
        "max" => match google_xhigh_support(&model) {
            Some(false) => "high",
            _ => "xhigh",
        },
        _ => return,
    };
    set_mapped_reasoning_effort(body_map, "Google", model_name, level, effort);
}

fn google_minimal_support(model: &str) -> Option<bool> {
    if model.contains("pro")
        || model.contains("gemini-2.5")
        || model.contains("gemini-3.8")
        || model.contains("gemini-4-hydrogen")
        || model.contains("gemini-4-neon")
        || model.contains("gemini-4-carbon")
        || model.contains("gemini-4-argon")
    {
        Some(false)
    } else if model.contains("gemini-3.6-flash")
        || model.contains("gemini-3.5-flash-lite")
        || model.contains("gemini-3.1-flash-lite")
        || model.contains("gemini-3-flash")
    {
        Some(true)
    } else {
        None
    }
}

fn google_xhigh_support(model: &str) -> Option<bool> {
    if model.contains("neon") || model.contains("hydrogen") {
        Some(true)
    } else if model.contains("gemini-4-carbon")
        || model.contains("gemini-4-argon")
        || model.contains("gemini-3.8")
        || model.contains("gemini-3.6")
        || model.contains("gemini-3.5")
        || model.contains("gemini-3.1")
        || model.contains("gemini-3-pro")
        || model.contains("gemini-3-flash")
        || model.contains("gemini-2.5")
    {
        Some(false)
    } else {
        None
    }
}

/// Cerebras exposes only top-level `reasoning_effort`, and each model family
/// supports a different subset. Unknown models keep valid values unchanged and
/// only translate levels that Cerebras does not define.
#[derive(Clone, Copy)]
enum CerebrasReasoningSupport {
    NoneLowMediumHigh,
    LowMediumHigh,
    LowHighMax,
    LowMediumHighMax,
}

fn cerebras_reasoning_support(model: &str) -> Option<CerebrasReasoningSupport> {
    if model.contains("gemma") || model.contains("qwen") || model.contains("glm-4.7") {
        Some(CerebrasReasoningSupport::NoneLowMediumHigh)
    } else if model.contains("gpt-oss") {
        Some(CerebrasReasoningSupport::LowMediumHigh)
    } else if model.contains("kimi-k3.1") || model.contains("kimi-k3-1") {
        Some(CerebrasReasoningSupport::LowMediumHighMax)
    } else if model.contains("glm-5.3") || model.contains("kimi-k3") {
        Some(CerebrasReasoningSupport::LowHighMax)
    } else {
        None
    }
}

fn apply_cerebras_thinking_level(
    body_map: &mut serde_json::Map<String, Value>,
    model_name: &str,
    level: &str,
) {
    let model = model_name.trim().to_ascii_lowercase();
    let effort = match cerebras_reasoning_support(&model) {
        Some(CerebrasReasoningSupport::NoneLowMediumHigh) => match level {
            "none" | "minimal" => "none",
            "low" | "medium" | "high" => level,
            "xhigh" | "max" => "high",
            _ => return,
        },
        Some(CerebrasReasoningSupport::LowMediumHigh) => match level {
            "none" | "minimal" => "low",
            "low" | "medium" | "high" => level,
            "xhigh" | "max" => "high",
            _ => return,
        },
        Some(CerebrasReasoningSupport::LowHighMax) => match level {
            "none" | "minimal" | "low" => "low",
            "medium" | "high" => "high",
            "xhigh" | "max" => "max",
            _ => return,
        },
        Some(CerebrasReasoningSupport::LowMediumHighMax) => match level {
            "none" | "minimal" => "low",
            "low" | "medium" | "high" => level,
            "xhigh" | "max" => "max",
            _ => return,
        },
        None => match level {
            "none" => "none",
            "minimal" => "low",
            "low" | "medium" | "high" => level,
            "xhigh" | "max" => "max",
            _ => return,
        },
    };
    set_mapped_reasoning_effort(body_map, "Cerebras", model_name, level, effort);
}

pub(crate) fn apply_thinking_level(
    body_map: &mut serde_json::Map<String, Value>,
    provider: &str,
    model_name: &str,
    thinking_level: &str,
) {
    let Some(level) = normalize_thinking_level(thinking_level) else {
        return;
    };
    let provider = provider.trim();

    if provider.eq_ignore_ascii_case("OpenRouter") {
        apply_openrouter_thinking_level(body_map, level);
        return;
    }
    if provider.eq_ignore_ascii_case("Google") {
        apply_google_thinking_level(body_map, model_name, level);
        return;
    }
    if provider.eq_ignore_ascii_case("Cerebras") {
        apply_cerebras_thinking_level(body_map, model_name, level);
        return;
    }
    if provider.eq_ignore_ascii_case("Ollama") || provider.eq_ignore_ascii_case("Ollama Cloud") {
        if level == "none" {
            // Ollama disables thinking with its own `think` flag. Omit
            // `reasoning_effort` for this request.
            body_map.insert("think".to_string(), json!(false));
        } else {
            set_reasoning_effort(body_map, level);
        }
        return;
    }
    if provider.eq_ignore_ascii_case("LM Studio") {
        // LM Studio applies the top-level `reasoning_effort`, including
        // "none"; the DeepSeek-specific `thinking` object is not portable.
        set_reasoning_effort(body_map, level);
        return;
    }
    if provider.eq_ignore_ascii_case("Unsloth Desktop") {
        if level == "none" {
            body_map.insert("enable_thinking".to_string(), json!(false));
        } else {
            set_reasoning_effort(body_map, level);
        }
        return;
    }

    // OpenCode Go/Zen DeepSeek uses Chat Completions
    // `thinking.type=disabled` and omits `reasoning_effort`. Keep this shape
    // for other proxied models until each family is validated independently.
    if level == "none" {
        body_map.insert("thinking".to_string(), json!({ "type": "disabled" }));
    } else {
        set_reasoning_effort(body_map, level);
    }
}

/// Returns the lowest broadly supported level to use after a token-limit
/// retry. `default` is intentionally left unset so a retry does not turn an
/// unspecified thinking level into an explicit one.
pub(crate) fn lower_thinking_level_for_retry(
    provider: &str,
    model_name: &str,
    current: &str,
) -> Option<&'static str> {
    let current = normalize_thinking_level(current)?;
    if matches!(current, "none" | "minimal" | "low") {
        return None;
    }

    let provider = provider.trim();
    let model = model_name.trim().to_ascii_lowercase();
    Some(if provider.eq_ignore_ascii_case("Google") {
        if model.contains("gemma") || google_minimal_support(&model) == Some(true) {
            "minimal"
        } else {
            "low"
        }
    } else if provider.eq_ignore_ascii_case("Cerebras") {
        if matches!(
            cerebras_reasoning_support(&model),
            Some(CerebrasReasoningSupport::NoneLowMediumHigh)
        ) {
            "none"
        } else {
            "low"
        }
    } else if provider.eq_ignore_ascii_case("Unsloth Desktop") && model.contains("gemma") {
        "none"
    } else {
        "low"
    })
}

/// Returns the Bearer token to attach to outgoing requests.
///
/// Empty keys and the local-provider placeholder "lm-studio" produce "" so the
/// request is sent without an Authorization header; this keeps keyless
/// endpoints such as OpenCode Zen working without an API key.
pub(crate) fn bearer_token(api_key: &str) -> String {
    let key = api_key.trim();
    if key.is_empty() || key.eq_ignore_ascii_case("lm-studio") {
        String::new()
    } else {
        key.to_string()
    }
}

pub async fn fetch_models_impl(
    api_base: &str,
    provider: &str,
    api_key: &str,
) -> Result<Vec<String>, String> {
    let client = Client::builder()
        .timeout(Duration::from_secs(5))
        .build()
        .unwrap();
    let url = if api_base.ends_with('/') {
        format!("{}models", api_base)
    } else {
        format!("{}/models", api_base)
    };

    let fallback_models = if provider.trim().eq_ignore_ascii_case("OpenRouter")
        || api_base.contains("openrouter.ai")
    {
        vec!["openrouter/auto".to_string()]
    } else if api_base.contains("googleapis.com") {
        GOOGLE_MODELS.iter().map(|&s| s.to_string()).collect()
    } else if api_base.contains("opencode.ai/zen/go") {
        OPENCODE_GO_MODELS.iter().map(|&s| s.to_string()).collect()
    } else if api_base.contains("opencode.ai/zen") {
        ZEN_MODELS.iter().map(|&s| s.to_string()).collect()
    } else if api_base.contains("cerebras.ai") {
        CEREBRAS_MODELS.iter().map(|&s| s.to_string()).collect()
    } else {
        LM_STUDIO_MODELS.iter().map(|&s| s.to_string()).collect()
    };

    let mut request = attach_opencode_headers(client.get(&url), provider, api_base);
    let bearer = bearer_token(api_key);
    if !bearer.is_empty() {
        request = request.bearer_auth(&bearer);
    }

    match request.send().await {
        Ok(res) => {
            if res.status().is_success() {
                if let Ok(model_list) = res.json::<ModelList>().await {
                    let models = model_list.model_names(provider);
                    if !models.is_empty() {
                        return Ok(models);
                    }
                }
            }
            Ok(fallback_models)
        }
        Err(_) => Ok(fallback_models),
    }
}

pub async fn generate_seed_impl(
    api_base: &str,
    provider: &str,
    model_name: &str,
    api_key: &str,
    system_prompt: &str,
    language: &str,
    temperature: f32,
    top_p: f32,
    input_seed: &str,
    thinking_level: &str,
) -> Result<String, String> {
    let client = Client::builder()
        .timeout(Duration::from_secs(120))
        .build()
        .unwrap();
    let prompt_templates = PromptTemplates::load(None);

    let prompt = if input_seed.trim().is_empty() {
        render_template(
            &prompt_templates.seed_empty,
            &[("language", language.to_string())],
        )
    } else {
        render_template(
            &prompt_templates.seed_expand,
            &[
                ("language", language.to_string()),
                ("input_seed", input_seed.to_string()),
            ],
        )
    };

    let mut temp = temperature;
    if model_name.to_ascii_lowercase().contains("kimi") {
        temp = 1.0;
    }

    let url = format!("{}/chat/completions", api_base.trim_end_matches('/'));
    let mut body_map = serde_json::Map::new();
    body_map.insert("model".to_string(), json!(model_name));
    body_map.insert(
        "messages".to_string(),
        json!([
            {"role": "system", "content": system_prompt},
            {"role": "user", "content": prompt}
        ]),
    );
    body_map.insert("temperature".to_string(), json!(temp));
    body_map.insert("top_p".to_string(), json!(top_p));
    body_map.insert("max_tokens".to_string(), json!(2000));

    apply_thinking_level(&mut body_map, provider, model_name, thinking_level);

    let request_body = Value::Object(body_map);

    let mut request =
        attach_opencode_headers(client.post(&url).json(&request_body), provider, api_base);
    let bearer = bearer_token(api_key);
    if !bearer.is_empty() {
        request = request.bearer_auth(&bearer);
    }
    let res = request.send().await.map_err(|e| e.to_string())?;

    let status = res.status();
    let response_json: Value = res
        .json()
        .await
        .map_err(|e| format!("Failed to parse response: {}", e))?;

    if status.is_success() {
        if let Some(error_msg) = finish_reason_error("Seed generation", &response_json) {
            return Err(error_msg.to_string());
        }
        if let Some(content) = response_json["choices"][0]["message"]["content"].as_str() {
            Ok(clean_thought_tags(content))
        } else {
            Err(format!("Invalid response format: {}", response_json))
        }
    } else {
        let err_msg = response_json["error"]["message"]
            .as_str()
            .or(response_json["message"].as_str())
            .unwrap_or("Unknown API error");
        Err(format!("API Error ({}): {}", status, err_msg))
    }
}

pub(crate) async fn chat_completion(
    api_base: &str,
    provider: &str,
    model_name: &str,
    api_key: &str,
    system_prompt: &str,
    prompt: &str,
    temperature: f32,
    top_p: f32,
    max_tokens: u32,
    repetition_penalty: f32,
    thinking_level: &str,
) -> Result<String, CompletionError> {
    let client = &*CHAT_CLIENT;
    let url = format!("{}/chat/completions", api_base.trim_end_matches('/'));

    let mut body_map = serde_json::Map::new();
    body_map.insert("model".to_string(), json!(model_name));
    body_map.insert(
        "messages".to_string(),
        json!([
            {"role": "system", "content": system_prompt},
            {"role": "user", "content": prompt}
        ]),
    );
    let mut temp = temperature;
    if model_name.to_ascii_lowercase().contains("kimi") {
        temp = 1.0;
    }
    body_map.insert("temperature".to_string(), json!(temp));
    body_map.insert("top_p".to_string(), json!(top_p));

    // Use the caller's budget within the model's advertised output limit.
    super::output_limits::apply_generation_output_limit(
        &mut body_map,
        api_base,
        provider,
        api_key,
        max_tokens,
    )
    .await;

    if !api_base.contains("googleapis.com")
        && !api_base.contains("opencode.ai")
        && !api_base.contains("cerebras.ai")
    {
        body_map.insert("repetition_penalty".to_string(), json!(repetition_penalty));
    }

    apply_thinking_level(&mut body_map, provider, model_name, thinking_level);

    let request_body = Value::Object(body_map);

    let mut request =
        attach_opencode_headers(client.post(&url).json(&request_body), provider, api_base);
    let bearer = bearer_token(api_key);
    if !bearer.is_empty() {
        request = request.bearer_auth(&bearer);
    }
    let res = request
        .send()
        .await
        .map_err(|e| CompletionError::Other(e.to_string()))?;

    let status = res.status();
    let response_json: Value = res
        .json()
        .await
        .map_err(|e| CompletionError::Other(format!("Failed to parse response: {}", e)))?;

    if status.is_success() {
        if !response_json["error"].is_null() {
            return Err(chat_api_error(status, &response_json));
        }
        if let Some(error_msg) = finish_reason_error("Chat completion", &response_json) {
            return Err(error_msg);
        }
        if let Some(content) = response_json["choices"][0]["message"]["content"].as_str() {
            Ok(clean_thought_tags(content))
        } else {
            Err(CompletionError::Other(format!(
                "Invalid response format: {}",
                response_json
            )))
        }
    } else {
        Err(chat_api_error(status, &response_json))
    }
}

#[cfg(test)]
mod tests {
    use super::{
        apply_thinking_level, attach_opencode_headers, lower_thinking_level_for_retry, ModelList,
        OPENCODE_USER_AGENT,
    };
    use reqwest::Client;
    use serde_json::Value;

    #[test]
    fn opencode_requests_have_stable_session_and_identifying_user_agent() {
        let client = Client::new();
        let first = attach_opencode_headers(
            client.post("https://opencode.ai/zen/go/v1/chat/completions"),
            "OpenCode Go",
            "https://opencode.ai/zen/go/v1",
        )
        .build()
        .unwrap();
        let second = attach_opencode_headers(
            client.post("https://opencode.ai/zen/go/v1/chat/completions"),
            "OpenCode Go",
            "https://opencode.ai/zen/go/v1",
        )
        .build()
        .unwrap();

        assert_eq!(
            first.headers().get("x-opencode-session"),
            second.headers().get("x-opencode-session")
        );
        assert!(first.headers().get("x-opencode-session").is_some());
        assert_eq!(
            first
                .headers()
                .get(reqwest::header::USER_AGENT)
                .and_then(|value| value.to_str().ok()),
            Some(OPENCODE_USER_AGENT)
        );
    }

    #[test]
    fn zen_requests_have_the_same_header_behavior() {
        let request = attach_opencode_headers(
            Client::new().post("https://opencode.ai/zen/v1/chat/completions"),
            "Zen",
            "https://opencode.ai/zen/v1",
        )
        .build()
        .unwrap();

        assert!(request.headers().get("x-opencode-session").is_some());
        assert_eq!(
            request
                .headers()
                .get(reqwest::header::USER_AGENT)
                .and_then(|value| value.to_str().ok()),
            Some(OPENCODE_USER_AGENT)
        );
    }

    #[test]
    fn non_opencode_requests_do_not_get_opencode_headers() {
        let request = attach_opencode_headers(
            Client::new().post("http://localhost:1234/v1/chat/completions"),
            "LM Studio",
            "http://localhost:1234/v1",
        )
        .build()
        .unwrap();

        assert!(request.headers().get("x-opencode-session").is_none());
        assert!(request.headers().get(reqwest::header::USER_AGENT).is_none());
    }

    #[test]
    fn default_thinking_level_omits_thinking_parameters() {
        let mut body = serde_json::Map::new();

        apply_thinking_level(&mut body, "LM Studio", "qwen/qwen3.5-35b-a3b", "default");

        assert!(!body.contains_key("thinking"));
        assert!(!body.contains_key("reasoning_effort"));
    }

    #[test]
    fn lm_studio_none_uses_reasoning_effort_none() {
        for level in ["none", "disable", "disabled"] {
            let mut body = serde_json::Map::new();

            apply_thinking_level(&mut body, "LM Studio", "qwen/qwen3.5-35b-a3b", level);

            assert_eq!(
                body.get("reasoning_effort"),
                Some(&Value::String("none".to_string()))
            );
            assert!(!body.contains_key("thinking"));
            assert!(!body.contains_key("think"));
        }
    }

    #[test]
    fn ollama_none_uses_think_false_without_reasoning_effort() {
        for provider in ["Ollama", "Ollama Cloud"] {
            for level in ["none", "disable", "disabled"] {
                let mut body = serde_json::Map::new();

                apply_thinking_level(&mut body, provider, "qwen/qwen3.5-35b-a3b", level);

                assert_eq!(body.get("think"), Some(&Value::Bool(false)));
                assert!(!body.contains_key("reasoning_effort"));
                assert!(!body.contains_key("thinking"));
            }
        }
    }

    #[test]
    fn opencode_deepseek_none_uses_thinking_disabled_without_reasoning_effort() {
        for provider in ["OpenCode Go", "Zen"] {
            for level in ["none", "disable", "disabled"] {
                let mut body = serde_json::Map::new();

                apply_thinking_level(&mut body, provider, "deepseek-v4-pro", level);

                assert_eq!(
                    body.get("thinking"),
                    Some(&serde_json::json!({ "type": "disabled" }))
                );
                assert!(!body.contains_key("reasoning_effort"));
                assert!(!body.contains_key("think"));
            }
        }
    }

    #[test]
    fn unsloth_none_uses_enable_thinking_false() {
        let mut body = serde_json::Map::new();

        apply_thinking_level(
            &mut body,
            "Unsloth Desktop",
            "unsloth/gemma-4-31b-it",
            "none",
        );

        assert_eq!(body.get("enable_thinking"), Some(&Value::Bool(false)));
        assert!(!body.contains_key("thinking"));
        assert!(!body.contains_key("reasoning_effort"));
    }

    #[test]
    fn named_thinking_levels_use_reasoning_effort() {
        for provider in ["LM Studio", "Ollama", "Ollama Cloud"] {
            for level in ["minimal", "low", "medium", "high", "xhigh", "max"] {
                let mut body = serde_json::Map::new();

                apply_thinking_level(&mut body, provider, "qwen/qwen3.5-35b-a3b", level);

                assert_eq!(
                    body.get("reasoning_effort"),
                    Some(&Value::String(level.to_string()))
                );
                assert!(!body.contains_key("thinking"));
            }
        }
    }

    #[test]
    fn cerebras_uses_supported_reasoning_effort_values() {
        for (model, level, expected) in [
            ("gemma-4-31b", "none", "none"),
            ("gemma-4-31b", "minimal", "none"),
            ("gemma-4-31b", "low", "low"),
            ("gemma-4-31b", "medium", "medium"),
            ("gemma-4-31b", "high", "high"),
            ("gemma-4-31b", "xhigh", "high"),
            ("gemma-4-31b", "max", "high"),
            ("gpt-oss-120b", "none", "low"),
            ("gpt-oss-120b", "minimal", "low"),
            ("gpt-oss-120b", "medium", "medium"),
            ("gpt-oss-120b", "max", "high"),
            ("qwen-3.8-27b", "none", "none"),
            ("qwen-3.8-27b", "minimal", "none"),
            ("qwen-3.8-27b", "medium", "medium"),
            ("qwen-3.8-27b", "xhigh", "high"),
            ("zai-glm-4.7", "none", "none"),
            ("zai-glm-4.7", "minimal", "none"),
            ("zai-glm-4.7", "xhigh", "high"),
            ("zai-glm-5.3-flash", "none", "low"),
            ("zai-glm-5.3-flash", "medium", "high"),
            ("zai-glm-5.3-flash", "high", "high"),
            ("zai-glm-5.3-flash", "xhigh", "max"),
            ("zai-glm-5.3-flash", "max", "max"),
            ("kimi-k3", "none", "low"),
            ("kimi-k3", "medium", "high"),
            ("kimi-k3", "max", "max"),
            ("kimi-k3.1-pro", "none", "low"),
            ("kimi-k3.1-pro", "medium", "medium"),
            ("kimi-k3.1-pro", "max", "max"),
            ("kimi-k3.1-pro", "xhigh", "max"),
            ("unknown-cerebras-model", "none", "none"),
            ("unknown-cerebras-model", "max", "max"),
        ] {
            let mut body = serde_json::Map::new();
            apply_thinking_level(&mut body, "Cerebras", model, level);
            assert_eq!(
                body.get("reasoning_effort"),
                Some(&Value::String(expected.to_string())),
                "{} / {}",
                model,
                level
            );
            assert!(!body.contains_key("thinking"));
        }
    }

    #[test]
    fn openrouter_thinking_uses_unified_reasoning_parameters() {
        for (level, expected) in [
            ("none", serde_json::json!({ "enabled": false })),
            ("disable", serde_json::json!({ "enabled": false })),
            ("minimal", serde_json::json!({ "effort": "minimal" })),
            ("low", serde_json::json!({ "effort": "low" })),
            ("medium", serde_json::json!({ "effort": "medium" })),
            ("high", serde_json::json!({ "effort": "high" })),
            ("xhigh", serde_json::json!({ "effort": "xhigh" })),
            ("max", serde_json::json!({ "effort": "max" })),
        ] {
            let mut body = serde_json::Map::new();
            apply_thinking_level(&mut body, "OpenRouter", "openrouter/auto", level);
            assert_eq!(
                body,
                serde_json::Map::from_iter([("reasoning".to_string(), expected)])
            );
        }
        let mut body = serde_json::Map::new();
        apply_thinking_level(&mut body, "OpenRouter", "openrouter/auto", "default");
        assert!(body.is_empty());
    }

    #[test]
    fn google_latest_aliases_do_not_clamp_unknown_levels() {
        for (level, expected) in [
            ("none", "low"),
            ("minimal", "minimal"),
            ("low", "low"),
            ("medium", "medium"),
            ("high", "high"),
            ("xhigh", "xhigh"),
            ("max", "xhigh"),
        ] {
            let mut body = serde_json::Map::new();
            apply_thinking_level(&mut body, "Google", "gemini-flash-latest", level);
            assert_eq!(
                body.get("reasoning_effort"),
                Some(&Value::String(expected.to_string())),
                "{}",
                level
            );
            assert!(!body.contains_key("thinking"));
            assert!(!body.contains_key("extra_body"));
        }
    }

    #[test]
    fn google_flash_can_disable_thinking_on_2_5_models() {
        let mut body = serde_json::Map::new();
        apply_thinking_level(&mut body, "Google", "gemini-2.5-flash", "none");
        assert_eq!(
            body.get("reasoning_effort"),
            Some(&Value::String("none".to_string()))
        );
    }

    #[test]
    fn google_latest_pro_alias_preserves_xhigh_but_maps_low_levels_to_low() {
        for (level, expected) in [
            ("none", "low"),
            ("minimal", "low"),
            ("xhigh", "xhigh"),
            ("max", "xhigh"),
        ] {
            let mut body = serde_json::Map::new();
            apply_thinking_level(&mut body, "Google", "gemini-pro-latest", level);
            assert_eq!(
                body.get("reasoning_effort"),
                Some(&Value::String(expected.to_string())),
                "{}",
                level
            );
        }
    }

    #[test]
    fn google_gemma_uses_thinking_level_instead_of_a_budget() {
        for (level, expected) in [
            ("none", "minimal"),
            ("minimal", "minimal"),
            ("low", "minimal"),
            ("medium", "high"),
            ("high", "high"),
            ("xhigh", "high"),
            ("max", "high"),
        ] {
            let mut body = serde_json::Map::new();
            apply_thinking_level(&mut body, "Google", "gemma-4-31b-it", level);
            assert_eq!(
                body.get("extra_body"),
                Some(&serde_json::json!({
                    "google": { "thinking_config": { "thinking_level": expected } }
                }))
            );
            assert!(!body.contains_key("reasoning_effort"));
            assert!(!body.contains_key("thinking"));
        }
    }

    #[test]
    fn google_known_model_capabilities_are_respected() {
        for (model, level, expected) in [
            ("gemini-3-pro-preview", "none", "low"),
            ("gemini-3-pro-preview", "minimal", "low"),
            ("gemini-3-pro-preview", "medium", "high"),
            ("gemini-3-pro-preview", "xhigh", "high"),
            ("gemini-3.1-pro-preview", "none", "low"),
            ("gemini-3.1-pro-preview", "minimal", "low"),
            ("gemini-3.1-pro-preview", "medium", "medium"),
            ("gemini-3.6-flash", "none", "minimal"),
            ("gemini-3.6-flash", "minimal", "minimal"),
            ("gemini-3.6-flash", "xhigh", "high"),
            ("gemini-3.5-flash-lite", "none", "minimal"),
            ("gemini-3.1-flash-lite", "none", "minimal"),
            ("gemini-3-flash", "none", "minimal"),
            ("gemini-3-flash", "xhigh", "high"),
            ("gemini-3.8-flash", "none", "low"),
            ("gemini-3.8-flash", "minimal", "low"),
            ("gemini-3.8-flash", "xhigh", "high"),
            ("gemini-4-carbon", "none", "low"),
            ("gemini-4-carbon", "minimal", "low"),
            ("gemini-4-carbon", "xhigh", "high"),
            ("gemini-4-hydrogen", "none", "low"),
            ("gemini-4-hydrogen", "xhigh", "xhigh"),
            ("gemini-4-hydrogen", "max", "xhigh"),
            ("gemini-4-future", "minimal", "minimal"),
            ("gemini-4-future", "xhigh", "xhigh"),
            ("gemini-4-future", "max", "xhigh"),
        ] {
            let mut body = serde_json::Map::new();
            apply_thinking_level(&mut body, "Google", model, level);
            assert_eq!(
                body.get("reasoning_effort"),
                Some(&Value::String(expected.to_string())),
                "{} / {}",
                model,
                level
            );
            assert!(!body.contains_key("thinking"));
            assert!(!body.contains_key("extra_body"));
        }
    }

    #[test]
    fn retry_lowering_keeps_default_and_selects_provider_safe_levels() {
        assert_eq!(
            lower_thinking_level_for_retry("LM Studio", "test-model", "default"),
            None
        );
        for level in ["none", "disable", "disabled", "minimal", "low"] {
            assert_eq!(
                lower_thinking_level_for_retry("LM Studio", "test-model", level),
                None,
                "{}",
                level
            );
        }
        assert_eq!(
            lower_thinking_level_for_retry("LM Studio", "test-model", "high"),
            Some("low")
        );
        assert_eq!(
            lower_thinking_level_for_retry("Google", "gemma-4-31b-it", "high"),
            Some("minimal")
        );
        assert_eq!(
            lower_thinking_level_for_retry("Google", "gemini-3.6-flash", "high"),
            Some("minimal")
        );
        assert_eq!(
            lower_thinking_level_for_retry("Google", "gemini-3.8-flash", "xhigh"),
            Some("low")
        );
        assert_eq!(
            lower_thinking_level_for_retry("Cerebras", "gemma-4-31b", "high"),
            Some("none")
        );
        assert_eq!(
            lower_thinking_level_for_retry("Cerebras", "qwen-3.8-27b", "high"),
            Some("none")
        );
        assert_eq!(
            lower_thinking_level_for_retry("Cerebras", "gpt-oss-120b", "high"),
            Some("low")
        );
        assert_eq!(
            lower_thinking_level_for_retry("Cerebras", "zai-glm-5.3-flash", "high"),
            Some("low")
        );
        assert_eq!(
            lower_thinking_level_for_retry("Unsloth Desktop", "gemma-4-31b-it", "high"),
            Some("none")
        );
    }

    #[test]
    fn openrouter_models_exclude_non_text_outputs() {
        let response = serde_json::json!({"data": [
            {"id": "vendor/text", "architecture": {"output_modalities": ["text"]}},
            {"id": "vendor/image", "architecture": {"output_modalities": ["image"]}},
            {"id": "vendor/mixed", "architecture": {"output_modalities": ["text", "image"]}},
            {"id": "vendor/legacy"}
        ]});
        let models: ModelList = serde_json::from_value(response.clone()).unwrap();
        assert_eq!(
            models.model_names("OpenRouter"),
            vec!["vendor/legacy", "vendor/mixed", "vendor/text"]
        );
        let models: ModelList = serde_json::from_value(response).unwrap();
        assert_eq!(models.model_names("LM Studio").len(), 4);
    }

    #[tokio::test]
    async fn openrouter_model_fetch_authenticates_and_falls_back_without_local_models() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        for (status, body, expected) in [
            (
                "200 OK",
                r#"{"data":[{"id":"vendor/text","architecture":{"output_modalities":["text"]}},{"id":"vendor/image","architecture":{"output_modalities":["image"]}}]}"#,
                vec!["vendor/text"],
            ),
            (
                "503 Service Unavailable",
                r#"{"error":{"message":"Unavailable"}}"#,
                vec!["openrouter/auto"],
            ),
        ] {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let base = format!("http://{}/api/v1", listener.local_addr().unwrap());
            let server = tokio::spawn(async move {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut request = Vec::new();
                let mut buffer = [0; 1024];
                while !request.windows(4).any(|part| part == b"\r\n\r\n") {
                    let count = socket.read(&mut buffer).await.unwrap();
                    assert!(count > 0 && request.len() < 8192);
                    request.extend_from_slice(&buffer[..count]);
                }
                let response = format!(
                    "HTTP/1.1 {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    status, body.len(), body,
                );
                socket.write_all(response.as_bytes()).await.unwrap();
                String::from_utf8(request).unwrap()
            });
            let models = super::fetch_models_impl(&base, "OpenRouter", "test-openrouter-key")
                .await
                .unwrap();
            assert_eq!(models, expected);
            let request = tokio::time::timeout(std::time::Duration::from_secs(10), server)
                .await
                .unwrap()
                .unwrap()
                .to_ascii_lowercase();
            assert!(request.starts_with("get /api/v1/models http/1.1\r\n"));
            assert!(request.contains("authorization: bearer test-openrouter-key\r\n"));
            assert!(!request.contains("x-opencode-session"));
        }
    }
}
