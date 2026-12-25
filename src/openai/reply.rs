//! Events from a Responses API reply, whether over WebSocket or SSE (port of `LiveReply`), and provider errors (port
//! of `ProviderError`). Only fixed server codes are read, never their text.

use serde_json::{Value, json};

use crate::core::clock::now_ms;
use crate::core::commands::LineAssembler;
use crate::core::log::Log;
use crate::core::model::{ModelError, ReplySink};

/// What ends a reply, for good or not. With it comes what the reply cost, if it cost anything.
pub const LAST_EVENTS: [&str; 4] = ["response.completed", "response.failed", "response.incomplete", "error"];

/// Events without a word that a reply can have between two of them. A whole one has about ten in all.
const MOST_WITHOUT_A_WORD: usize = 1_000;

/// Whether a reply of at most `most` tokens has sent more events than it can have: almost each one brings one of them. It does not
/// keep to its limit, so it is not going to end, and only closing its connection stops it.
pub fn is_endless(events: usize, most: usize) -> bool {
    events > most + MOST_WITHOUT_A_WORD
}

/// Tokens in a reply.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Usage {
    pub input: u64,
    /// Read from the cache.
    pub cached: u64,
    /// Written to the cache for 30 minutes (costs 1.25× input) and for 12 hours (2.5×).
    pub written: u64,
    pub written_long: u64,
    pub output: u64,
}

impl Usage {
    /// None too if it is null, as in a reply that failed before it began.
    pub fn of(response: &Value) -> Option<Usage> {
        let usage = response.get("usage").filter(|u| u.is_object())?;
        let details = usage.get("input_tokens_details").or_else(|| usage.get("input_token_details"));
        let number = |v: Option<&Value>| v.and_then(Value::as_u64).unwrap_or(0);
        let writes = details.and_then(|d| d.get("cache_write_tokens_details"));
        let written_long = number(writes.and_then(|w| w.get("ttl_12h_tokens")));
        let written = match writes.and_then(|w| w.get("ttl_30m_tokens")).and_then(Value::as_u64) {
            Some(n) => n,
            None => number(details.and_then(|d| d.get("cache_write_tokens"))).saturating_sub(written_long),
        };
        Some(Usage {
            input: number(usage.get("input_tokens")),
            cached: number(details.and_then(|d| d.get("cached_tokens"))),
            written,
            written_long,
            output: number(usage.get("output_tokens")),
        })
    }

    pub fn fields(&self) -> Value {
        json!({
            "input_tokens": self.input,
            "cached_tokens": self.cached,
            "cache_write_tokens": self.written + self.written_long,
            "output_tokens": self.output,
        })
    }
}

// MARK: Errors

pub fn error(code: &str) -> ModelError {
    let hint = match code {
        "missing_key" => "Missing OpenAI API key.",
        "unauthorized" => "OpenAI rejected the API key. Check it.",
        "forbidden" | "model_not_found" => "This API key cannot use the model. Check model in the settings.",
        "bad_request" => "OpenAI rejected the request.",
        "rate_limited" => "OpenAI asks to wait. Try again in a moment.",
        "quota_exceeded" => "Your OpenAI account is out of credit. Check your billing.",
        "server_error" => "OpenAI failed. Try again in a moment.",
        "timeout" => "OpenAI did not answer in time. Try again in a moment.",
        "network" | "stream_ended" => "Connection lost. Check your network and try again.",
        "redirect_refused" => "OpenAI answered with a redirect, which is not followed.",
        "budget_spent" => "Spending limit reached. Raise it in Settings.",
        "spend_unreadable" => "What was spent cannot be read (spend.jsonl), so the limit cannot be kept. Try again in a moment.",
        "endless_reply" => "OpenAI's answer did not end. Try again.",
        "paused" => "The app is paused.",
        _ => "Could not read the model's answer.",
    };
    ModelError::new(code, hint)
}

/// A failure the server named with a code.
pub fn failure(code: Option<&str>) -> ModelError {
    let code = code.unwrap_or("").to_ascii_lowercase();
    if code.contains("insufficient_quota") {
        error("quota_exceeded")
    } else if code.contains("rate_limit") {
        error("rate_limited")
    } else if code.contains("invalid_api_key") {
        error("unauthorized")
    } else if code.contains("server_error") || code.contains("overloaded") {
        error("server_error")
    } else if code.contains("image") {
        error("bad_request")
    } else {
        error("invalid_response")
    }
}

/// An HTTP status that is not 200. The body is only scanned for known codes and never copied.
pub fn from_status(status: u16, body: &str) -> ModelError {
    match status {
        401 => error("unauthorized"),
        403 => error("forbidden"),
        404 => error("model_not_found"),
        408 => error("timeout"),
        429 if body.contains("insufficient_quota") => error("quota_exceeded"),
        429 => error("rate_limited"),
        300..=399 => error("redirect_refused"),
        400..=499 => error("bad_request"),
        500..=599 => error("server_error"),
        _ => error("invalid_response"),
    }
}

/// The error code of an `error` or `response.failed` event.
pub fn error_code(event: &Value) -> Option<String> {
    let error = event.get("response").and_then(|r| r.get("error")).filter(|e| e.is_object()).or_else(|| event.get("error"));
    // The type says that there is no credit left; the code has changed (`credit_balance_exhausted`).
    if error.and_then(|e| e.get("type")).and_then(Value::as_str) == Some("insufficient_quota") {
        return Some("insufficient_quota".into());
    }
    let code = error
        .and_then(|e| e.get("code").and_then(Value::as_str).or_else(|| e.get("type").and_then(Value::as_str)))
        .or_else(|| event.get("code").and_then(Value::as_str));
    code.map(str::to_string)
}

/// What `response_done` points to in a complete reply: tokens, level, and effort.
pub fn done_fields(response: Option<&Value>) -> Value {
    let mut fields = response.and_then(Usage::of).map_or(json!({}), |u| u.fields());
    if let Some(r) = response {
        fields["tier"] = r["service_tier"].clone();
        fields["effort"] = r["reasoning"]["effort"].clone();
    }
    fields
}

/// The reply to a request no one was reading (the task ended first): it costs the same, so it is logged in the task
/// log, marked as late.
pub fn log_late(log: &Log, response: &Value) {
    let mut fields = done_fields(Some(response));
    fields["late"] = json!(true);
    log.write("response_done", fields);
}

// MARK: The reply

/// Follows the events of a reply, however they arrive.
#[derive(Default)]
pub struct Reply {
    assembler: LineAssembler,
    /// The model is at work, even if all that it has said is that it thinks.
    pub has_begun: bool,
    /// Part of the text has already arrived, so the request must not be sent again.
    pub has_output: bool,
    pub lines: usize,
    pub id: Option<String>,
    pub usage: Option<Usage>,
    /// The message and the part of it to which the last text belongs, and whether the server sent it in full.
    source: (Option<String>, Option<i64>),
    is_whole: bool,
    /// The server closed a message before its end. Why, only the end of the reply says.
    is_cut: bool,
    /// Events since the last word.
    wordless: usize,
}

impl Reply {
    fn hand(&mut self, complete: Vec<String>, sink: &mut dyn ReplySink) {
        self.lines += complete.len();
        for line in complete {
            sink.line(line, now_ms());
        }
    }

    /// True when the reply is complete. Fails if it failed or was cut off.
    pub fn take(&mut self, event: &Value, log: &Log, sink: &mut dyn ReplySink) -> Result<bool, ModelError> {
        let response = event.get("response");
        let kind = event["type"].as_str();
        let has_words = kind == Some("response.output_text.delta") && event["delta"].as_str().is_some_and(|text| !text.trim().is_empty());
        self.wordless = if has_words { 0 } else { self.wordless + 1 };
        self.has_begun |= !matches!(kind, Some("response.created" | "response.queued" | "response.in_progress"));
        match kind {
            Some("response.created") => log.write("request_accepted", json!({})),
            // Nothing runs after a message that was cut.
            Some("response.output_text.delta" | "response.completed") if self.is_cut => return Err(error("stream_ended")),
            Some("response.output_text.delta") => {
                let next = (event["item_id"].as_str().map(str::to_string), event["content_index"].as_i64());
                if next != self.source {
                    // The rest of a line never arrives from another message: a half command must not be completed by
                    // accident.
                    let rest = self.assembler.flush();
                    if !rest.is_empty() && !self.is_whole {
                        return Err(error("invalid_response"));
                    }
                    self.hand(rest, sink);
                }
                (self.source, self.is_whole) = (next, false);
                if !self.has_output {
                    log.write("first_output", json!({}));
                    sink.first(now_ms());
                    self.has_output = true;
                }
                let lines = self.assembler.push(event["delta"].as_str().unwrap_or(""));
                self.hand(lines, sink);
            }
            Some("response.output_item.done") => {
                let item = &event["item"];
                if item["type"] == "message" {
                    self.is_cut |= item["status"] == "incomplete";
                    self.is_whole = item["status"] == "completed" && item["id"].as_str() == self.source.0.as_deref();
                }
            }
            Some("response.completed") => {
                let rest = self.assembler.flush();
                self.hand(rest, sink);
                self.id = response.and_then(|r| r["id"].as_str()).map(str::to_string);
                self.usage = response.and_then(Usage::of);
                log.write("response_done", done_fields(response));
                return Ok(true);
            }
            Some("response.incomplete") if event["response"]["incomplete_details"]["reason"] == "max_output_tokens" => {
                return Err(error("endless_reply"));
            }
            Some("response.failed" | "response.incomplete" | "error") => {
                return Err(failure(error_code(event).as_deref()));
            }
            _ => {}
        }
        // It says nothing, and each event would put the clock of whoever waits for it back to zero.
        if self.wordless > MOST_WITHOUT_A_WORD { Err(error("endless_reply")) } else { Ok(false) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Lines(Vec<String>, usize);

    impl ReplySink for Lines {
        fn first(&mut self, _at: f64) {
            self.1 += 1;
        }

        fn line(&mut self, text: String, _at: f64) {
            self.0.push(text);
        }
    }

    fn delta(text: &str) -> Value {
        json!({"type": "response.output_text.delta", "item_id": "m1", "content_index": 0, "delta": text})
    }

    #[test]
    fn hands_over_lines_as_they_complete() {
        let (log, _) = Log::memory();
        let mut reply = Reply::default();
        let mut sink = Lines::default();
        assert!(!reply.take(&json!({"type": "response.created"}), &log, &mut sink).unwrap());
        reply.take(&delta("click 1"), &log, &mut sink).unwrap();
        assert!(sink.0.is_empty());
        reply.take(&delta("0 20\ndone"), &log, &mut sink).unwrap();
        assert_eq!(sink.0, vec!["click 10 20"]);
        let done = json!({"type": "response.completed", "response": {"id": "resp_9", "service_tier": "priority",
            "usage": {"input_tokens": 5000, "input_tokens_details": {"cached_tokens": 3600}, "output_tokens": 12}}});
        assert!(reply.take(&done, &log, &mut sink).unwrap());
        assert_eq!(sink.0, vec!["click 10 20", "done"]);
        assert_eq!((sink.1, reply.lines, reply.id.as_deref()), (1, 2, Some("resp_9")));
        assert_eq!(reply.usage, Some(Usage { input: 5000, cached: 3600, output: 12, ..Default::default() }));
        // What is written in the cache, with or without the duration detail.
        let with_detail = json!({"usage": {"input_tokens": 3000, "output_tokens": 5, "input_tokens_details": {
            "cached_tokens": 1200, "cache_write_tokens": 1500,
            "cache_write_tokens_details": {"ttl_30m_tokens": 1000, "ttl_12h_tokens": 500}}}});
        let u = Usage::of(&with_detail).unwrap();
        assert_eq!((u.cached, u.written, u.written_long), (1200, 1000, 500));
        let plain = json!({"usage": {"input_tokens": 3000, "output_tokens": 5,
            "input_tokens_details": {"cached_tokens": 0, "cache_write_tokens": 1500}}});
        assert_eq!(Usage::of(&plain).unwrap().written, 1500);
        // One that failed before it began cost nothing, and there is nothing to write down.
        assert_eq!(Usage::of(&json!({"usage": null})), None);
    }

    #[test]
    fn half_a_line_never_joins_another_message() {
        let (log, _) = Log::memory();
        let mut reply = Reply::default();
        let mut sink = Lines::default();
        reply.take(&delta("click 1"), &log, &mut sink).unwrap();
        let other = json!({"type": "response.output_text.delta", "item_id": "m2", "content_index": 0, "delta": "0 20\n"});
        assert_eq!(reply.take(&other, &log, &mut sink).unwrap_err().code, "invalid_response");
    }

    /// There can be half a command in a message that the server did not finish, and what comes behind is not what it was going to be.
    #[test]
    fn nothing_runs_after_a_message_that_was_cut() {
        let cut = json!({"type": "response.output_item.done", "item": {"type": "message", "id": "m1", "status": "incomplete"}});
        let other = json!({"type": "response.output_text.delta", "item_id": "m2", "content_index": 0, "delta": "done\n"});
        for next in [delta("0 20\n"), other, json!({"type": "response.completed", "response": {"id": "r"}})] {
            let (log, _) = Log::memory();
            let (mut reply, mut sink) = (Reply::default(), Lines::default());
            reply.take(&delta("click 1"), &log, &mut sink).unwrap();
            assert!(!reply.take(&cut, &log, &mut sink).unwrap());
            assert_eq!(reply.take(&next, &log, &mut sink).unwrap_err().code, "stream_ended", "{next}");
            assert!(sink.0.is_empty(), "{:?}", sink.0);
        }
    }

    /// Only one that says nothing is not waited for. With words, it goes on up to its limit, and it has some events more than tokens.
    #[test]
    fn a_long_reply_is_not_one_that_does_not_end() {
        let (log, _) = Log::memory();
        let (mut reply, mut sink) = (Reply::default(), Lines::default());
        let lines = 2 * MOST_WITHOUT_A_WORD;
        for _ in 0..lines {
            reply.take(&delta("wait 10\n"), &log, &mut sink).unwrap();
        }
        assert_eq!(sink.0.len(), lines);
        assert!(!is_endless(lines + 20, lines));
    }

    #[test]
    fn server_failures_map_to_codes() {
        let (log, _) = Log::memory();
        let mut sink = Lines::default();
        let failed = json!({"type": "response.failed", "response": {"error": {"code": "rate_limit_exceeded", "message": "secreto"}}});
        let e = Reply::default().take(&failed, &log, &mut sink).unwrap_err();
        assert_eq!(e.code, "rate_limited");
        assert!(!e.hint.contains("secreto"));
        assert_eq!(from_status(429, "{\"code\":\"insufficient_quota\"}").code, "quota_exceeded");
        assert_eq!(from_status(503, "").code, "server_error");
        // As it came from the server on 22 December 2026, over the socket and over HTTPS.
        let empty = json!({"type": "error", "error": {"type": "insufficient_quota", "code": "credit_balance_exhausted", "message": "x"}});
        assert_eq!(Reply::default().take(&empty, &log, &mut sink).unwrap_err().code, "quota_exceeded");
        assert_eq!(failure(error_code(&empty).as_deref()).code, "quota_exceeded");
        assert_eq!(from_status(429, &empty["error"].to_string()).code, "quota_exceeded");
        // A reply can be cut for something else than its limit.
        let filtered = json!({"type": "response.incomplete", "response": {"incomplete_details": {"reason": "content_filter"}}});
        assert_eq!(Reply::default().take(&filtered, &log, &mut sink).unwrap_err().code, "invalid_response");
    }
}
