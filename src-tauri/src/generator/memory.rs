use super::api::{chat_completion, lower_thinking_level_for_retry, CompletionError};
use super::text::{split_text_by_char_budget, summary_input_char_budget};
use super::types::{ChapterMemory, ClosedArcMemory, NovelMetadata};
use crate::continuity_json::{
    char_bigrams, parse_continuity_payload, sanitize_keywords, ContinuityUpdatePayload,
};
use crate::plot_structure::{planned_arc_guidance_for_chapter, PlotArcBoundary};
use crate::prompt_templates::{render_template, PromptTemplates};
use std::collections::{HashMap, HashSet, VecDeque};
use std::time::Duration;
use tokio::time::sleep;

const RECENT_CHAPTER_LIMIT: usize = 4;
const RECENT_BEAT_COOLDOWN_CHAPTER_LIMIT: usize = 3;
const RECENT_BEAT_COOLDOWN_LIMIT: usize = 8;
const RECENT_BEAT_COOLDOWN_ITEM_MAX_CHARS: usize = 220;
const RELATIONSHIP_STATE_LIMIT: usize = 12;
const SCENE_PATTERN_MEMORY_LIMIT: usize = 12;
const EXPRESSION_COOLDOWN_CHAPTER_LIMIT: usize = 4;
const EXPRESSION_COOLDOWN_LIMIT: usize = 8;
const HARD_EXPRESSION_COOLDOWN_COUNT: usize = 10;
const STRONG_EXPRESSION_COOLDOWN_COUNT: usize = 5;
const REBUILD_SUMMARY_PAUSE_MS_LOCAL: u64 = 250;
const REBUILD_SUMMARY_PAUSE_MS_GOOGLE: u64 = 1500;
const CONTINUITY_UPDATE_MAX_ATTEMPTS: usize = 3;
const CONTINUITY_UPDATE_RETRY_DELAY_MS: u64 = 1000;
pub(crate) const CONTINUITY_FALLBACK_WARNING_THRESHOLD: u32 = 3;
const MEMORY_OUTPUT_MAX_TOKENS: u32 = 20_000;
const SUMMARY_COMPACT_MAX_TOKENS: u32 = 2_000;
const CONTINUITY_COMPACT_MAX_TOKENS: u32 = 2_400;
const SUMMARY_SPLIT_MIN_CHARS: usize = 1_200;
const SUMMARY_MAX_RETRIES: usize = 3;

#[derive(Clone, Copy, PartialEq, Eq)]
struct MemoryRequestBudget<'a> {
    max_tokens: u32,
    thinking_level: &'a str,
    provider: &'a str,
    model_name: &'a str,
}

impl<'a> MemoryRequestBudget<'a> {
    fn new(thinking_level: &'a str, provider: &'a str, model_name: &'a str) -> Self {
        Self {
            max_tokens: MEMORY_OUTPUT_MAX_TOKENS,
            thinking_level,
            provider,
            model_name,
        }
    }

    fn adjust_for_limit(&mut self, error: &CompletionError, compact_max_tokens: u32) -> bool {
        let previous = *self;
        match error {
            CompletionError::RequestTokenLimit(_) => self.max_tokens = compact_max_tokens,
            CompletionError::OutputLimit(_) => {}
            CompletionError::Other(_) => return false,
        }
        // Lower only an explicitly high level, and only to a level the
        // provider/model can actually accept. `default` stays unset so a retry
        // does not silently introduce an explicit thinking parameter.
        if let Some(level) =
            lower_thinking_level_for_retry(self.provider, self.model_name, self.thinking_level)
        {
            self.thinking_level = level;
        }
        *self != previous
    }
}

pub(crate) struct ChapterSummary {
    pub text: String,
    pub used_excerpts: bool,
}

async fn summarize_text_with_templates(
    api_base: &str,
    provider: &str,
    model_name: &str,
    api_key: &str,
    summary_input: &str,
    language: &str,
    templates: &PromptTemplates,
    budget: &mut MemoryRequestBudget<'_>,
) -> Result<String, CompletionError> {
    let prompt = render_template(
        &templates.chapter_summary,
        &[
            ("language", language.to_string()),
            ("chapter_text", summary_input.to_string()),
        ],
    );

    let mut retries = 0;
    loop {
        let error = match chat_completion(
            api_base,
            provider,
            model_name,
            api_key,
            &templates.chapter_summary_system,
            &prompt,
            0.5,
            0.95,
            budget.max_tokens,
            1.0,
            budget.thinking_level,
        )
        .await
        {
            Ok(summary) if !summary.trim().is_empty() => return Ok(summary),
            Ok(_) => CompletionError::Other("Empty summary response.".to_string()),
            Err(error) => error,
        };
        if !matches!(error, CompletionError::Other(_)) {
            if retries == SUMMARY_MAX_RETRIES
                || !budget.adjust_for_limit(&error, SUMMARY_COMPACT_MAX_TOKENS)
            {
                return Err(error);
            }
        }
        if retries == SUMMARY_MAX_RETRIES {
            return Err(CompletionError::Other(format!(
                "Summary generation failed after {} retries ({} attempts): {}",
                SUMMARY_MAX_RETRIES,
                SUMMARY_MAX_RETRIES + 1,
                error
            )));
        }
        retries += 1;
        println!(
            "[Backend] Summary attempt {} failed: {}. Retrying ({}/{}) with max_tokens={} and thinking level {:?}...",
            retries, error, retries, SUMMARY_MAX_RETRIES, budget.max_tokens, budget.thinking_level
        );
        sleep(Duration::from_secs(1)).await;
    }
}

fn summary_from_excerpts(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let excerpt_len = SUMMARY_SPLIT_MIN_CHARS / 3;
    let excerpts = if chars.len() <= SUMMARY_SPLIT_MIN_CHARS {
        text.to_string()
    } else {
        [
            0,
            (chars.len() - excerpt_len) / 2,
            chars.len() - excerpt_len,
        ]
        .into_iter()
        .map(|start| chars[start..start + excerpt_len].iter().collect::<String>())
        .collect::<Vec<_>>()
        .join("\n…\n")
    };
    format!("[Chapter excerpts]\n{excerpts}")
}

pub(crate) async fn summarize_chapter_with_templates(
    api_base: &str,
    provider: &str,
    model_name: &str,
    api_key: &str,
    chapter_text: &str,
    language: &str,
    target_tokens: u32,
    templates: &PromptTemplates,
    thinking_level: &str,
) -> Result<ChapterSummary, String> {
    let char_budget = summary_input_char_budget(target_tokens);
    let chunks = split_text_by_char_budget(chapter_text, char_budget);

    if chunks.is_empty() {
        return Err("Cannot summarize an empty chapter.".to_string());
    }

    let total_chunks = chunks.len();
    let mut budget = MemoryRequestBudget::new(thinking_level, provider, model_name);
    let mut used_excerpts = false;
    let mut chunk_summaries = Vec::new();
    for (idx, chunk) in chunks.into_iter().enumerate() {
        let mut pending = VecDeque::from([(chunk, true)]);
        let mut summaries = Vec::new();
        while let Some((part, can_split)) = pending.pop_front() {
            let input = if total_chunks > 1 {
                format!("[Chapter part {}/{}]\n{}", idx + 1, total_chunks, part)
            } else {
                part.clone()
            };
            match summarize_text_with_templates(
                api_base,
                provider,
                model_name,
                api_key,
                &input,
                language,
                templates,
                &mut budget,
            )
            .await
            {
                Ok(summary) => summaries.push(summary),
                Err(CompletionError::Other(error)) => {
                    return Err(if total_chunks > 1 {
                        format!(
                            "Summary generation failed for chapter part {}/{}: {}",
                            idx + 1,
                            total_chunks,
                            error
                        )
                    } else {
                        error
                    });
                }
                Err(error) => {
                    let char_count = part.chars().count();
                    if can_split && char_count > SUMMARY_SPLIT_MIN_CHARS {
                        println!(
                            "[Backend] Summary hit a token limit. Splitting the input: {error}"
                        );
                        pending.extend(
                            split_text_by_char_budget(&part, char_count.div_ceil(2))
                                .into_iter()
                                .map(|piece| (piece, false)),
                        );
                    } else {
                        println!(
                            "[Backend] Summary hit a token limit. Using chapter excerpts: {error}"
                        );
                        summaries.push(summary_from_excerpts(&part));
                        used_excerpts = true;
                    }
                }
            }
        }
        let summary = summaries.join("\n\n");
        chunk_summaries.push(if total_chunks > 1 {
            format!("Part {}:\n{}", idx + 1, summary.trim())
        } else {
            summary
        });
    }

    Ok(ChapterSummary {
        text: chunk_summaries.join("\n\n"),
        used_excerpts,
    })
}

fn format_chapter_memories(chapters: &VecDeque<ChapterMemory>) -> String {
    if chapters.is_empty() {
        return "None yet.".to_string();
    }

    chapters
        .iter()
        .map(|entry| format!("Chapter {}:\n{}", entry.chapter, entry.summary.trim()))
        .collect::<Vec<_>>()
        .join("\n\n")
}

fn normalize_memory_item(raw: &str) -> String {
    raw.trim()
        .trim_start_matches(|c: char| matches!(c, '-' | '*' | '•' | ' ' | '\t'))
        .trim_matches(|c: char| matches!(c, '"' | '\'' | '`'))
        .trim()
        .to_string()
}

fn memory_lines_from_text(text: &str) -> Vec<String> {
    text.lines()
        .map(normalize_memory_item)
        .filter(|line| !line.is_empty())
        .collect()
}

fn format_story_state(items: &[String]) -> String {
    let mut normalized = Vec::new();

    for item in items {
        let cleaned = normalize_memory_item(item);
        if cleaned.is_empty() {
            continue;
        }

        let upper = cleaned.to_uppercase();
        if upper.starts_with("FACT:") || upper.starts_with("OPEN:") {
            normalized.push(format!("- {}", cleaned));
        } else {
            normalized.push(format!("- OPEN: {}", cleaned));
        }
    }

    if normalized.is_empty() {
        "None yet.".to_string()
    } else {
        normalized.join("\n")
    }
}

fn format_character_state(items: &[String]) -> String {
    let mut normalized = Vec::new();

    for item in items {
        let cleaned = normalize_memory_item(item);
        if cleaned.is_empty() {
            continue;
        }

        let upper = cleaned.to_uppercase();
        if upper.starts_with("CHAR:") {
            normalized.push(format!("- {}", cleaned));
        } else {
            normalized.push(format!("- CHAR: {}", cleaned));
        }
    }

    normalized.join("\n")
}

fn format_relationship_state(items: &[String]) -> String {
    let mut normalized = Vec::new();

    for item in items {
        let cleaned = normalize_memory_item(item);
        if cleaned.is_empty() {
            continue;
        }

        let upper = cleaned.to_uppercase();
        if upper.starts_with("REL:") {
            normalized.push(format!("- {}", cleaned));
        } else {
            normalized.push(format!("- REL: {}", cleaned));
        }

        if normalized.len() >= RELATIONSHIP_STATE_LIMIT {
            break;
        }
    }

    normalized.join("\n")
}

fn format_arc_memory(items: &[String]) -> String {
    let mut normalized = Vec::new();

    for item in items {
        let cleaned = normalize_memory_item(item);
        if cleaned.is_empty() {
            continue;
        }

        let upper = cleaned.to_uppercase();
        if upper.starts_with("ARC:") {
            normalized.push(format!("- {}", cleaned));
        } else {
            normalized.push(format!("- ARC: {}", cleaned));
        }
    }

    if normalized.is_empty() {
        String::new()
    } else {
        normalized.join("\n")
    }
}

fn cooldown_threshold(phrase: &str) -> usize {
    let len = phrase.chars().count();
    if len <= 2 {
        8
    } else if len <= 4 {
        4
    } else {
        3
    }
}

fn recent_text_for_expression_cooldown_from_chapters(
    full_text: &str,
    chapters: &HashMap<u32, String>,
) -> String {
    if chapters.is_empty() {
        return full_text
            .chars()
            .rev()
            .take(20000)
            .collect::<String>()
            .chars()
            .rev()
            .collect();
    }

    let mut chapter_numbers: Vec<u32> = chapters.keys().cloned().collect();
    chapter_numbers.sort_unstable();
    let start = chapter_numbers
        .len()
        .saturating_sub(EXPRESSION_COOLDOWN_CHAPTER_LIMIT);

    chapter_numbers[start..]
        .iter()
        .filter_map(|chapter| chapters.get(chapter))
        .cloned()
        .collect::<Vec<_>>()
        .join("\n\n")
}

pub(crate) fn strip_dialogue_for_expression_cooldown(text: &str) -> String {
    let mut stripped = String::with_capacity(text.len());
    let mut quote_stack: Vec<char> = Vec::new();

    for ch in text.chars() {
        if let Some(close_quote) = quote_stack.last().copied() {
            if ch == close_quote {
                quote_stack.pop();
            }
            stripped.push(if ch == '\n' { '\n' } else { ' ' });
            continue;
        }

        let close_quote = match ch {
            '"' => Some('"'),
            '“' => Some('”'),
            '「' => Some('」'),
            '『' => Some('』'),
            '«' => Some('»'),
            _ => None,
        };

        if let Some(close_quote) = close_quote {
            quote_stack.push(close_quote);
            stripped.push(' ');
        } else {
            stripped.push(ch);
        }
    }

    stripped
}

pub(crate) fn build_expression_cooldown_from_chapters(
    full_text: &str,
    chapters: &HashMap<u32, String>,
    language: &str,
    templates: &PromptTemplates,
) -> Vec<String> {
    let recent_text = recent_text_for_expression_cooldown_from_chapters(full_text, chapters);
    let narration_text = strip_dialogue_for_expression_cooldown(&recent_text);
    build_expression_cooldown_from_text(&narration_text, language, templates)
}

fn build_expression_cooldown_from_text(
    recent_text: &str,
    language: &str,
    templates: &PromptTemplates,
) -> Vec<String> {
    if recent_text.trim().is_empty() {
        return Vec::new();
    }

    let mut items = templates
        .expression_cooldown_phrases(language)
        .iter()
        .filter_map(|phrase| {
            let count = recent_text.matches(phrase).count();
            if count >= cooldown_threshold(phrase) {
                Some((phrase.clone(), count))
            } else {
                None
            }
        })
        .collect::<Vec<_>>();

    items.sort_by(|(left_phrase, left_count), (right_phrase, right_count)| {
        right_count
            .cmp(left_count)
            .then_with(|| left_phrase.cmp(right_phrase))
    });

    items
        .into_iter()
        .take(EXPRESSION_COOLDOWN_LIMIT)
        .map(|(phrase, count)| format_expression_cooldown_item(&phrase, count))
        .collect()
}

fn expression_cooldown_level(count: usize) -> &'static str {
    if count >= HARD_EXPRESSION_COOLDOWN_COUNT {
        "hard cooldown"
    } else if count >= STRONG_EXPRESSION_COOLDOWN_COUNT {
        "strong cooldown"
    } else {
        "soft cooldown"
    }
}

fn format_expression_cooldown_item(phrase: &str, count: usize) -> String {
    format!(
        "{} ({}: recently used {} times)",
        phrase,
        expression_cooldown_level(count),
        count
    )
}

pub(crate) fn format_expression_cooldown(items: &[String]) -> String {
    items
        .iter()
        .map(|item| normalize_memory_item(item))
        .filter(|item| !item.is_empty())
        .take(EXPRESSION_COOLDOWN_LIMIT)
        .map(|item| format!("- {}", item))
        .collect::<Vec<_>>()
        .join("\n")
}

fn trim_to_char_limit(text: &str, limit: usize) -> String {
    let mut trimmed = text.chars().take(limit).collect::<String>();
    if text.chars().count() > limit {
        trimmed.push_str("...");
    }
    trimmed
}

fn recent_summary_beat_lines(summary: &str) -> Vec<String> {
    summary
        .lines()
        .map(normalize_memory_item)
        .filter(|line| {
            let lower = line.to_lowercase();
            !line.is_empty()
                && lower != "none yet."
                && lower != "none"
                && line.chars().count() >= 12
        })
        .collect()
}

pub(crate) fn format_recent_beat_cooldown(chapters: &VecDeque<ChapterMemory>) -> String {
    if chapters.is_empty() {
        return String::new();
    }

    let mut seen = HashSet::new();
    let mut items = Vec::new();
    let start = chapters
        .len()
        .saturating_sub(RECENT_BEAT_COOLDOWN_CHAPTER_LIMIT);

    for entry in chapters.iter().skip(start) {
        for line in recent_summary_beat_lines(&entry.summary) {
            let key = line
                .chars()
                .filter(|ch| !ch.is_whitespace() && !ch.is_ascii_punctuation())
                .collect::<String>()
                .to_lowercase();
            if key.is_empty() || !seen.insert(key) {
                continue;
            }

            items.push(format!(
                "- Chapter {} beat to avoid replaying unchanged: {}",
                entry.chapter,
                trim_to_char_limit(&line, RECENT_BEAT_COOLDOWN_ITEM_MAX_CHARS)
            ));

            if items.len() >= RECENT_BEAT_COOLDOWN_LIMIT {
                break;
            }
        }

        if items.len() >= RECENT_BEAT_COOLDOWN_LIMIT {
            break;
        }
    }

    items.join("\n")
}

fn cooldown_until_chapter(item: &str) -> Option<u32> {
    let lower = item.to_ascii_lowercase();
    let markers = [
        "cooldown_until_chapter",
        "cooldown_until",
        "cooldown until chapter",
        "cooldown until",
        "until chapter",
    ];

    for marker in markers {
        let Some(idx) = lower.find(marker) else {
            continue;
        };
        let tail = &item[idx + marker.len()..];
        let mut digits = String::new();
        let mut started = false;
        for ch in tail.chars() {
            if ch.is_ascii_digit() {
                digits.push(ch);
                started = true;
            } else if started {
                break;
            }
        }
        if let Ok(value) = digits.parse::<u32>() {
            return Some(value);
        }
    }

    None
}

pub(crate) fn format_scene_pattern_cooldown(patterns: &[String], chapter: u32) -> String {
    let mut seen = HashSet::new();
    let mut items = Vec::new();

    for pattern in patterns {
        let cleaned = normalize_memory_item(pattern);
        if cleaned.is_empty() {
            continue;
        }

        if let Some(until) = cooldown_until_chapter(&cleaned) {
            if chapter > until {
                continue;
            }
        }

        let key = cleaned
            .chars()
            .filter(|ch| !ch.is_whitespace() && !ch.is_ascii_punctuation())
            .collect::<String>()
            .to_lowercase();
        if key.is_empty() || !seen.insert(key) {
            continue;
        }

        let normalized = if cleaned.to_uppercase().starts_with("SCENE:") {
            cleaned
        } else {
            format!("SCENE: {}", cleaned)
        };
        items.push(format!(
            "- {}",
            trim_to_char_limit(&normalized, RECENT_BEAT_COOLDOWN_ITEM_MAX_CHARS)
        ));

        if items.len() >= SCENE_PATTERN_MEMORY_LIMIT {
            break;
        }
    }

    items.join("\n")
}

fn format_scene_patterns(items: &[String]) -> Vec<String> {
    let mut normalized = Vec::new();
    let mut seen = HashSet::new();

    for item in items {
        let cleaned = normalize_memory_item(item);
        if cleaned.is_empty() {
            continue;
        }

        let canonical = if cleaned.to_uppercase().starts_with("SCENE:") {
            cleaned
        } else {
            format!("SCENE: {}", cleaned)
        };
        let key = canonical
            .chars()
            .filter(|ch| !ch.is_whitespace() && !ch.is_ascii_punctuation())
            .collect::<String>()
            .to_lowercase();
        if key.is_empty() || !seen.insert(key) {
            continue;
        }

        normalized.push(canonical);
        if normalized.len() >= SCENE_PATTERN_MEMORY_LIMIT {
            break;
        }
    }

    normalized
}

fn memory_text_has_signal(text: &str) -> bool {
    let trimmed = text.trim();
    !trimmed.is_empty() && !trimmed.eq_ignore_ascii_case("none yet.")
}

fn compact_memory_is_empty(meta: &NovelMetadata) -> bool {
    meta.recent_chapters.is_empty()
        && meta.closed_arcs.is_empty()
        && meta.recent_scene_patterns.is_empty()
        && !memory_text_has_signal(&meta.story_state)
        && !memory_text_has_signal(&meta.character_state)
        && !memory_text_has_signal(&meta.relationship_state)
        && !memory_text_has_signal(&meta.current_arc)
}

fn has_previous_chapter_summary(meta: &NovelMetadata, start_chapter: u32) -> bool {
    if start_chapter <= 1 {
        return true;
    }

    let previous_chapter = start_chapter.saturating_sub(1);
    meta.recent_chapters
        .iter()
        .any(|entry| entry.chapter == previous_chapter && !entry.summary.trim().is_empty())
}

// The checkpoint describes the first chapter not yet applied to compact memory.
// current_chapter tracks written text and may be ahead of this checkpoint.
pub(crate) fn context_reconstruction_start(meta: &NovelMetadata, start_chapter: u32) -> Option<u32> {
    if start_chapter <= 1 {
        return None;
    }

    if let Some(from) = meta.memory_rebuild_from_chapter {
        return Some(if from >= 1
            && from < start_chapter
            && (from == 1 || has_previous_chapter_summary(meta, from))
        {
            from
        } else {
            1
        });
    }

    if compact_memory_is_empty(meta) {
        return Some(1);
    }

    if !has_previous_chapter_summary(meta, start_chapter) {
        // Older saves mark a failed summary as a full rebuild. Their existing
        // summaries and continuity state still form a usable recovery baseline.
        return Some(
            meta.recent_chapters
                .iter()
                .filter(|entry| !entry.summary.trim().is_empty())
                .map(|entry| entry.chapter)
                .max()
                .filter(|&chapter| chapter < start_chapter - 1)
                .map_or(1, |chapter| chapter + 1),
        );
    }

    if meta.needs_memory_rebuild && meta.continuity_fallback_count == 0 {
        Some(1)
    } else {
        None
    }
}

pub(crate) fn reconstruction_summary_pause(api_base: &str) -> Duration {
    if api_base.contains("googleapis.com") {
        Duration::from_millis(REBUILD_SUMMARY_PAUSE_MS_GOOGLE)
    } else {
        Duration::from_millis(REBUILD_SUMMARY_PAUSE_MS_LOCAL)
    }
}

#[cfg(test)]
mod recovery_tests {
    use super::*;

    fn memory_through(chapter: u32) -> NovelMetadata {
        let mut meta = NovelMetadata::new("English", 20, "seed");
        meta.current_chapter = chapter;
        meta.story_state = "OPEN: saved continuity".into();
        meta.recent_chapters.push_back(ChapterMemory {
            chapter,
            summary: "Saved summary".into(),
        });
        meta
    }

    #[test]
    fn valid_memory_and_continuity_fallback_need_no_reconstruction() {
        let mut meta = memory_through(9);
        assert_eq!(context_reconstruction_start(&meta, 10), None);
        meta.needs_memory_rebuild = true;
        meta.continuity_fallback_count = 3;
        assert_eq!(context_reconstruction_start(&meta, 10), None);
        assert_eq!(context_reconstruction_start(&meta, 1), None);
    }

    #[test]
    fn missing_summary_reuses_previous_memory_including_legacy_failure_saves() {
        let mut meta = memory_through(8);
        meta.current_chapter = 9;
        assert_eq!(context_reconstruction_start(&meta, 10), Some(9));
        meta.needs_memory_rebuild = true;
        assert_eq!(context_reconstruction_start(&meta, 10), Some(9));
        // Repeated failures retain the same recovery point across disk reloads.
        meta.memory_rebuild_from_chapter = Some(9);
        let saved = serde_json::to_string(&meta).unwrap();
        let restored = serde_json::from_str(&saved).unwrap();
        assert_eq!(context_reconstruction_start(&restored, 10), Some(9));
    }

    #[test]
    fn interrupted_reconstruction_resumes_at_checkpoint() {
        let mut meta = memory_through(5);
        meta.current_chapter = 19;
        meta.needs_memory_rebuild = true;
        meta.memory_rebuild_from_chapter = Some(6);
        assert_eq!(context_reconstruction_start(&meta, 20), Some(6));
    }

    #[test]
    fn absent_invalid_or_explicitly_invalidated_memory_rebuilds_from_start() {
        let empty = NovelMetadata::new("English", 20, "seed");
        assert_eq!(context_reconstruction_start(&empty, 10), Some(1));
        let mut meta = memory_through(9);
        meta.needs_memory_rebuild = true;
        assert_eq!(context_reconstruction_start(&meta, 10), Some(1));
        for checkpoint in [0, 8, 10, 100] {
            meta.memory_rebuild_from_chapter = Some(checkpoint);
            assert_eq!(context_reconstruction_start(&meta, 10), Some(1));
        }
        meta.memory_rebuild_from_chapter = None;
        meta.recent_chapters[0].summary.clear();
        assert_eq!(context_reconstruction_start(&meta, 10), Some(1));
    }

    #[test]
    fn token_limit_retry_keeps_default_thinking_level_unset() {
        let mut budget = MemoryRequestBudget::new("default", "LM Studio", "test-model");
        assert!(budget.adjust_for_limit(
            &CompletionError::RequestTokenLimit("request too large".into()),
            SUMMARY_COMPACT_MAX_TOKENS,
        ));
        assert_eq!(budget.max_tokens, SUMMARY_COMPACT_MAX_TOKENS);
        assert_eq!(budget.thinking_level, "default");
    }

    #[test]
    fn token_limit_retry_uses_provider_safe_lowest_level() {
        for (provider, model, expected) in [
            ("Google", "gemma-4-31b-it", "minimal"),
            ("Google", "gemini-3.6-flash", "minimal"),
            ("Google", "gemini-3.1-flash-lite", "minimal"),
            ("Google", "gemini-3.8-flash", "low"),
            ("Cerebras", "gemma-4-31b", "none"),
            ("Cerebras", "qwen-3.8-27b", "none"),
            ("Cerebras", "gpt-oss-120b", "low"),
            ("Cerebras", "zai-glm-5.3-flash", "low"),
            ("Unsloth Desktop", "gemma-4-31b-it", "none"),
            ("LM Studio", "qwen/qwen3.5-35b-a3b", "low"),
        ] {
            let mut budget = MemoryRequestBudget::new("high", provider, model);
            assert!(budget.adjust_for_limit(
                &CompletionError::RequestTokenLimit("request too large".into()),
                SUMMARY_COMPACT_MAX_TOKENS,
            ));
            assert_eq!(budget.max_tokens, SUMMARY_COMPACT_MAX_TOKENS);
            assert_eq!(budget.thinking_level, expected, "{} / {}", provider, model);
        }
    }
}

fn truncate_for_log(text: &str, max_chars: usize) -> String {
    let mut truncated = text.chars().take(max_chars).collect::<String>();
    if text.chars().count() > max_chars {
        truncated.push_str("...");
    }
    truncated
}

struct ContinuityUpdateResult {
    payload: ContinuityUpdatePayload,
    used_fallback: bool,
}

async fn update_continuity_memory(
    api_base: &str,
    provider: &str,
    model_name: &str,
    api_key: &str,
    story_state: &str,
    character_state: &str,
    relationship_state: &str,
    current_arc: &str,
    current_arc_start_chapter: u32,
    planned_arc_guidance: &str,
    recent_scene_patterns: &[String],
    recent_chapters: &VecDeque<ChapterMemory>,
    latest_summary: &ChapterMemory,
    language: &str,
    templates: &PromptTemplates,
    thinking_level: &str,
) -> ContinuityUpdateResult {
    let base_prompt = render_template(
        &templates.continuity_update,
        &[
            ("language", language.to_string()),
            (
                "current_arc_start_chapter",
                current_arc_start_chapter.to_string(),
            ),
            (
                "story_state",
                if story_state.trim().is_empty() {
                    "None yet.".to_string()
                } else {
                    story_state.trim().to_string()
                },
            ),
            (
                "character_state",
                if character_state.trim().is_empty() {
                    "None yet.".to_string()
                } else {
                    character_state.trim().to_string()
                },
            ),
            (
                "relationship_state",
                if relationship_state.trim().is_empty() {
                    "None yet.".to_string()
                } else {
                    relationship_state.trim().to_string()
                },
            ),
            (
                "current_arc",
                if current_arc.trim().is_empty() {
                    "None yet.".to_string()
                } else {
                    current_arc.trim().to_string()
                },
            ),
            (
                "recent_scene_patterns",
                if recent_scene_patterns.is_empty() {
                    "None yet.".to_string()
                } else {
                    recent_scene_patterns
                        .iter()
                        .map(|item| format!("- {}", normalize_memory_item(item)))
                        .collect::<Vec<_>>()
                        .join("\n")
                },
            ),
            ("planned_arc_guidance", planned_arc_guidance.to_string()),
            (
                "recent_chapter_summaries",
                format_chapter_memories(recent_chapters),
            ),
            ("latest_chapter", latest_summary.chapter.to_string()),
            ("latest_summary", latest_summary.summary.trim().to_string()),
        ],
    );

    let fallback_story_state_lines = if story_state.trim().is_empty() {
        vec![format!("OPEN: {}", latest_summary.summary.trim())]
    } else {
        memory_lines_from_text(story_state)
    };
    let fallback_character_state_lines = if character_state.trim().is_empty() {
        Vec::new()
    } else {
        memory_lines_from_text(character_state)
    };
    let fallback_relationship_state_lines = if relationship_state.trim().is_empty() {
        Vec::new()
    } else {
        memory_lines_from_text(relationship_state)
    };
    let fallback_current_arc_lines = if current_arc.trim().is_empty() {
        vec![format!("ARC: {}", latest_summary.summary.trim())]
    } else {
        memory_lines_from_text(current_arc)
    };
    let fallback_keywords = sanitize_keywords(&vec![latest_summary.summary.clone()]);
    let fallback_scene_patterns = if recent_scene_patterns.is_empty() {
        Vec::new()
    } else {
        recent_scene_patterns.to_vec()
    };
    let fallback_payload = || ContinuityUpdateResult {
        payload: ContinuityUpdatePayload {
            story_state: fallback_story_state_lines.clone(),
            character_state: fallback_character_state_lines.clone(),
            relationship_state: fallback_relationship_state_lines.clone(),
            current_arc: fallback_current_arc_lines.clone(),
            current_arc_keywords: fallback_keywords.clone(),
            recent_scene_patterns: fallback_scene_patterns.clone(),
            close_current_arc: false,
            closed_arc_summary: Vec::new(),
            closed_arc_keywords: Vec::new(),
        },
        used_fallback: true,
    };

    let mut retry_feedback: Option<String> = None;
    let mut budget = MemoryRequestBudget::new(thinking_level, provider, model_name);

    for attempt in 0..CONTINUITY_UPDATE_MAX_ATTEMPTS {
        let prompt = if let Some(feedback) = &retry_feedback {
            render_template(
                &templates.continuity_retry,
                &[
                    ("base_prompt", base_prompt.clone()),
                    ("feedback", feedback.clone()),
                ],
            )
        } else {
            base_prompt.clone()
        };

        match chat_completion(
            api_base,
            provider,
            model_name,
            api_key,
            &templates.continuity_system,
            &prompt,
            0.2,
            0.9,
            budget.max_tokens,
            1.0,
            budget.thinking_level,
        )
        .await
        {
            Ok(raw) => {
                if let Some(payload) = parse_continuity_payload(&raw) {
                    return ContinuityUpdateResult {
                        payload,
                        used_fallback: false,
                    };
                }

                let excerpt = truncate_for_log(&raw, 600);
                if attempt + 1 < CONTINUITY_UPDATE_MAX_ATTEMPTS {
                    println!(
                        "[Backend] Continuity payload attempt {} returned invalid JSON/schema. Retrying...",
                        attempt + 1
                    );
                    retry_feedback = Some(format!(
                        "The previous response was not a usable continuity payload. \
                        It must be a single valid JSON object with concise keyword arrays and no extra text. \
                        Previous response excerpt: {}",
                        excerpt
                    ));
                    sleep(Duration::from_millis(CONTINUITY_UPDATE_RETRY_DELAY_MS)).await;
                    continue;
                }

                println!(
                    "[Backend] Continuity payload parse failed after {} attempts. Falling back to conservative memory update. Last raw response: {}",
                    CONTINUITY_UPDATE_MAX_ATTEMPTS,
                    excerpt
                );
                return fallback_payload();
            }
            Err(error) => {
                if !matches!(error, CompletionError::Other(_)) {
                    if attempt + 1 < CONTINUITY_UPDATE_MAX_ATTEMPTS
                        && budget.adjust_for_limit(&error, CONTINUITY_COMPACT_MAX_TOKENS)
                    {
                        println!(
                            "[Backend] Continuity update hit a token limit: {}. Retrying with max_tokens={} and thinking level {:?}...",
                            error, budget.max_tokens, budget.thinking_level
                        );
                        // Keep the request shorter after a token limit.
                        retry_feedback = None;
                        sleep(Duration::from_millis(CONTINUITY_UPDATE_RETRY_DELAY_MS)).await;
                        continue;
                    }
                    println!("[Backend] Continuity update hit a token limit. Using conservative memory: {error}");
                    return fallback_payload();
                }
                if attempt + 1 < CONTINUITY_UPDATE_MAX_ATTEMPTS {
                    println!(
                        "[Backend] Continuity update attempt {} failed: {}. Retrying...",
                        attempt + 1,
                        error
                    );
                    retry_feedback = Some(format!(
                        "The previous attempt failed before producing a usable payload ({error}). \
                        Return exactly one valid JSON object that matches the schema."
                    ));
                    sleep(Duration::from_millis(CONTINUITY_UPDATE_RETRY_DELAY_MS)).await;
                    continue;
                }

                println!(
                    "[Backend] Continuity update request failed after {} attempts. Falling back to conservative memory update. Error: {}",
                    CONTINUITY_UPDATE_MAX_ATTEMPTS,
                    error
                );
                return fallback_payload();
            }
        }
    }

    fallback_payload()
}

pub(crate) fn select_relevant_closed_arc(
    closed_arcs: &[ClosedArcMemory],
    chapter_plot: Option<&String>,
    current_arc: &str,
    current_arc_keywords: &[String],
    current_arc_start_chapter: u32,
) -> Option<ClosedArcMemory> {
    if closed_arcs.is_empty() {
        return None;
    }

    let mut query_text = String::new();
    if let Some(plot) = chapter_plot {
        query_text.push_str(plot);
        query_text.push('\n');
    }
    query_text.push_str(current_arc);

    let query_keywords = sanitize_keywords(current_arc_keywords);
    let query_bigrams = char_bigrams(&query_text);
    if query_keywords.is_empty() && query_bigrams.is_empty() {
        return None;
    }

    let best = closed_arcs
        .iter()
        .filter(|arc| arc.end_chapter < current_arc_start_chapter)
        .map(|arc| {
            let (keyword_score, keyword_signal) =
                keyword_recall_score(&arc.keywords, &query_keywords);
            let arc_bigrams = char_bigrams(&arc.summary);
            let bigram_overlap = arc_bigrams.intersection(&query_bigrams).count() as i32;
            let score = keyword_score + bigram_overlap;
            (arc, score, keyword_signal, bigram_overlap)
        })
        .max_by_key(|(arc, score, _, _)| (*score, arc.end_chapter as i32));

    match best {
        Some((arc, _score, keyword_signal, bigram_overlap))
            if keyword_signal > 0 || bigram_overlap >= 2 =>
        {
            Some(arc.clone())
        }
        _ => None,
    }
}

pub(crate) fn latest_closed_arc_before_current(
    closed_arcs: &[ClosedArcMemory],
    current_arc_start_chapter: u32,
) -> Option<ClosedArcMemory> {
    closed_arcs
        .iter()
        .filter(|arc| arc.end_chapter < current_arc_start_chapter)
        .max_by_key(|arc| (arc.end_chapter, arc.start_chapter))
        .cloned()
}

fn closed_arc_matches_boundary(arc: &ClosedArcMemory, boundary: &PlotArcBoundary) -> bool {
    arc.end_chapter == boundary.end_chapter
        || (arc.start_chapter <= boundary.start_chapter && arc.end_chapter >= boundary.end_chapter)
}

fn due_planned_arc_boundary<'a>(
    boundaries: &'a [PlotArcBoundary],
    meta: &NovelMetadata,
    current_chapter: u32,
    total_chapters: u32,
) -> Option<&'a PlotArcBoundary> {
    let active_start = meta.current_arc_start_chapter.max(1);

    boundaries
        .iter()
        .filter(|boundary| boundary.end_chapter < total_chapters)
        .filter(|boundary| boundary.end_chapter <= current_chapter)
        .filter(|boundary| boundary.end_chapter >= active_start)
        .filter(|boundary| {
            !meta
                .closed_arcs
                .iter()
                .any(|arc| closed_arc_matches_boundary(arc, boundary))
        })
        .min_by_key(|boundary| boundary.end_chapter)
}

fn push_unique_arc_item(items: &mut Vec<String>, seen: &mut HashSet<String>, raw: &str) {
    let cleaned = normalize_memory_item(raw);
    if cleaned.is_empty() {
        return;
    }

    let key = cleaned
        .chars()
        .filter(|ch| ch.is_alphanumeric())
        .flat_map(|ch| ch.to_lowercase())
        .collect::<String>();
    if key.is_empty() || !seen.insert(key) {
        return;
    }

    items.push(cleaned);
}

fn keyword_match_key(text: &str) -> String {
    text.chars()
        .filter(|ch| ch.is_alphanumeric())
        .flat_map(|ch| ch.to_lowercase())
        .collect()
}

fn keyword_recall_score(arc_keywords: &[String], query_keywords: &[String]) -> (i32, i32) {
    let arc_keys = arc_keywords
        .iter()
        .map(|keyword| keyword_match_key(keyword))
        .filter(|key| !key.is_empty())
        .collect::<HashSet<_>>();
    let query_keys = query_keywords
        .iter()
        .map(|keyword| keyword_match_key(keyword))
        .filter(|key| !key.is_empty())
        .collect::<HashSet<_>>();

    let mut score = 0;
    let mut signal = 0;

    for query_key in &query_keys {
        if arc_keys.contains(query_key) {
            score += 100;
            signal += 1;
            continue;
        }

        let partial_match = arc_keys.iter().any(|arc_key| {
            query_key.chars().count() >= 3
                && arc_key.chars().count() >= 3
                && (query_key.contains(arc_key) || arc_key.contains(query_key))
        });
        if partial_match {
            score += 40;
            signal += 1;
        }
    }

    (score, signal)
}

fn closed_arc_summary_from_boundary(
    boundary: &PlotArcBoundary,
    fallback_arc_summary: &str,
    latest_summary: Option<&str>,
) -> String {
    let mut items = Vec::new();
    let mut seen = HashSet::new();

    for item in &boundary.summary_items {
        push_unique_arc_item(&mut items, &mut seen, item);
        if items.len() >= 3 {
            break;
        }
    }

    for item in memory_lines_from_text(fallback_arc_summary) {
        push_unique_arc_item(&mut items, &mut seen, &item);
        if items.len() >= 6 {
            break;
        }
    }

    if let Some(summary) = latest_summary {
        for item in memory_lines_from_text(summary) {
            push_unique_arc_item(&mut items, &mut seen, &item);
            if items.len() >= 8 {
                break;
            }
        }
    }

    if items.is_empty() {
        items.push(format!(
            "ARC: {} covered Chapters {}-{}.",
            boundary.name, boundary.start_chapter, boundary.end_chapter
        ));
    }

    format_arc_memory(&items)
}

fn closed_arc_keywords_from_boundary(
    boundary: &PlotArcBoundary,
    fallback_keywords: &[String],
) -> Vec<String> {
    let mut sources = Vec::new();
    sources.extend(fallback_keywords.iter().cloned());
    sources.extend(boundary.keywords.clone());
    if sources.is_empty() {
        sources.push(boundary.name.clone());
    }

    sanitize_keywords(&sources).into_iter().take(8).collect()
}

fn planned_boundary_for_chapter(
    boundaries: &[PlotArcBoundary],
    chapter: u32,
) -> Option<&PlotArcBoundary> {
    boundaries
        .iter()
        .find(|boundary| boundary.start_chapter <= chapter && chapter <= boundary.end_chapter)
        .or_else(|| {
            boundaries
                .iter()
                .filter(|boundary| boundary.start_chapter > chapter)
                .min_by_key(|boundary| boundary.start_chapter)
        })
}

pub(crate) fn ensure_current_arc_has_signal(
    meta: &mut NovelMetadata,
    boundaries: &[PlotArcBoundary],
    chapter: u32,
    total_chapters: u32,
    fallback_text: Option<&str>,
    fallback_keywords: &[String],
) {
    if chapter == 0 || chapter > total_chapters {
        return;
    }

    let boundary = planned_boundary_for_chapter(boundaries, chapter);

    if meta.current_arc.trim().is_empty() {
        let mut items = Vec::new();
        let mut seen = HashSet::new();

        if let Some(boundary) = boundary {
            push_unique_arc_item(
                &mut items,
                &mut seen,
                &format!(
                    "ARC: {} begins at Chapter {} and should carry forward the consequences of the previous arc.",
                    boundary.name, chapter
                ),
            );
            for item in &boundary.summary_items {
                push_unique_arc_item(&mut items, &mut seen, item);
                if items.len() >= 5 {
                    break;
                }
            }
        }

        if let Some(text) = fallback_text {
            for item in memory_lines_from_text(text) {
                push_unique_arc_item(&mut items, &mut seen, &item);
                if items.len() >= 6 {
                    break;
                }
            }
        }

        if items.is_empty() {
            items.push(format!(
                "ARC: Chapter {} starts the next active arc; carry forward the previous arc's consequences into the new objective.",
                chapter
            ));
        }

        meta.current_arc = format_arc_memory(&items);
    }

    if meta.current_arc_keywords.is_empty() {
        let mut sources = Vec::new();
        sources.extend(fallback_keywords.iter().cloned());
        if let Some(boundary) = boundary {
            sources.push(boundary.name.clone());
            sources.extend(boundary.keywords.clone());
            sources.extend(boundary.summary_items.clone());
        }
        if let Some(text) = fallback_text {
            sources.push(text.to_string());
        }
        sources.push(meta.current_arc.clone());

        meta.current_arc_keywords = sanitize_keywords(&sources).into_iter().take(8).collect();
        if meta.current_arc_keywords.is_empty() {
            meta.current_arc_keywords = vec!["active objective".to_string()];
        }
    }
}

pub(crate) fn sanitize_closed_arc_memory(mut arc: ClosedArcMemory) -> ClosedArcMemory {
    let mut sources = arc.keywords.clone();
    sources.push(arc.summary.clone());

    let keywords = sanitize_keywords(&sources)
        .into_iter()
        .take(8)
        .collect::<Vec<_>>();
    if !keywords.is_empty() {
        arc.keywords = keywords;
    }

    arc
}

pub(crate) fn close_due_planned_arcs(
    meta: &mut NovelMetadata,
    boundaries: &[PlotArcBoundary],
    current_chapter: u32,
    total_chapters: u32,
    fallback_arc_summary: &str,
    fallback_arc_keywords: &[String],
    latest_summary: Option<&str>,
    clear_current_arc_at_latest_boundary: bool,
) {
    while let Some(boundary) =
        due_planned_arc_boundary(boundaries, meta, current_chapter, total_chapters).cloned()
    {
        let start_chapter = meta
            .current_arc_start_chapter
            .max(1)
            .max(boundary.start_chapter)
            .min(boundary.end_chapter);
        let summary =
            closed_arc_summary_from_boundary(&boundary, fallback_arc_summary, latest_summary);
        let keywords = closed_arc_keywords_from_boundary(&boundary, fallback_arc_keywords);

        if !summary.trim().is_empty() {
            meta.closed_arcs.push(ClosedArcMemory {
                start_chapter,
                end_chapter: boundary.end_chapter,
                summary,
                keywords,
            });
        }

        meta.current_arc_start_chapter = boundary.end_chapter + 1;

        if clear_current_arc_at_latest_boundary && boundary.end_chapter == current_chapter {
            meta.current_arc.clear();
            meta.current_arc_keywords.clear();
        }
    }
}

pub(crate) fn save_generation_state_to_disk(
    meta: &NovelMetadata,
    novel_filename: &str,
    full_text: &str,
) -> Result<(), String> {
    let meta_json = serde_json::to_string_pretty(meta).map_err(|e| e.to_string())?;
    crate::novel_store::save(novel_filename, full_text, &meta_json)
}

pub(crate) async fn apply_chapter_memory_update(
    meta: &mut NovelMetadata,
    chapter_number: u32,
    chapter_summary: String,
    total_chapters: u32,
    plot_arc_boundaries: &[PlotArcBoundary],
    api_base: &str,
    provider: &str,
    model_name: &str,
    api_key: &str,
    language: &str,
    templates: &PromptTemplates,
    thinking_level: &str,
) -> bool {
    let latest_summary = ChapterMemory {
        chapter: chapter_number,
        summary: chapter_summary,
    };

    meta.recent_chapters.push_back(latest_summary.clone());
    if meta.recent_chapters.len() > RECENT_CHAPTER_LIMIT {
        meta.recent_chapters.pop_front();
    }

    let previous_arc_summary = meta.current_arc.clone();
    let previous_arc_keywords = meta.current_arc_keywords.clone();
    let planned_arc_guidance = planned_arc_guidance_for_chapter(
        plot_arc_boundaries,
        meta.current_arc_start_chapter.max(1),
        chapter_number,
        total_chapters,
    );
    let continuity_result = update_continuity_memory(
        api_base,
        provider,
        model_name,
        api_key,
        &meta.story_state,
        &meta.character_state,
        &meta.relationship_state,
        &meta.current_arc,
        meta.current_arc_start_chapter.max(1),
        &planned_arc_guidance,
        &meta.recent_scene_patterns,
        &meta.recent_chapters,
        &latest_summary,
        language,
        templates,
        thinking_level,
    )
    .await;
    let continuity = continuity_result.payload;

    meta.story_state = format_story_state(&continuity.story_state);
    meta.character_state = format_character_state(&continuity.character_state);
    meta.relationship_state = format_relationship_state(&continuity.relationship_state);
    meta.current_arc = format_arc_memory(&continuity.current_arc);
    meta.current_arc_keywords = sanitize_keywords(&continuity.current_arc_keywords);
    meta.recent_scene_patterns = format_scene_patterns(&continuity.recent_scene_patterns);
    if continuity_result.used_fallback {
        meta.continuity_fallback_count = meta.continuity_fallback_count.saturating_add(1);
    } else {
        meta.continuity_fallback_count = 0;
        meta.needs_memory_rebuild = false;
    }

    if continuity.close_current_arc && chapter_number < total_chapters {
        let closed_summary = if continuity.closed_arc_summary.is_empty() {
            previous_arc_summary.trim().to_string()
        } else {
            format_arc_memory(&continuity.closed_arc_summary)
        };

        if !closed_summary.trim().is_empty() {
            meta.closed_arcs.push(ClosedArcMemory {
                start_chapter: meta.current_arc_start_chapter.max(1),
                end_chapter: chapter_number,
                summary: closed_summary,
                keywords: {
                    let keyword_sources = previous_arc_keywords
                        .iter()
                        .cloned()
                        .chain(continuity.closed_arc_keywords.iter().cloned())
                        .collect::<Vec<_>>();
                    let keywords = sanitize_keywords(&keyword_sources);
                    if keywords.is_empty() {
                        previous_arc_keywords.clone()
                    } else {
                        keywords
                    }
                },
            });
        }

        meta.current_arc_start_chapter = chapter_number + 1;
    }

    close_due_planned_arcs(
        meta,
        plot_arc_boundaries,
        chapter_number,
        total_chapters,
        &previous_arc_summary,
        &previous_arc_keywords,
        Some(&latest_summary.summary),
        true,
    );

    ensure_current_arc_has_signal(
        meta,
        plot_arc_boundaries,
        if chapter_number < total_chapters {
            chapter_number.saturating_add(1)
        } else {
            chapter_number
        },
        total_chapters,
        Some(&latest_summary.summary),
        &previous_arc_keywords,
    );

    continuity_result.used_fallback
}
