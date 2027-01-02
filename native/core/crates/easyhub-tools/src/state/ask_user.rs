//! `ask_user`: 1–4 multiple-choice questions put to the user through the session's approval
//! gate (`item/tool/requestUserInput`); the call waits until the user answers or dismisses the
//! card or the turn is cancelled. There is no wait limit.

use std::collections::HashSet;
use std::sync::Arc;

use async_trait::async_trait;
use easyhub_core_api::domain::approval::ApprovalAsk;
use easyhub_core_api::domain::approval::ApprovalKind;
use easyhub_core_api::domain::tool::Tool;
use easyhub_core_api::domain::tool::ToolContext;
use easyhub_core_api::domain::tool::ToolOutcome;
use easyhub_core_api::domain::tool::ToolSpec;
use easyhub_protocol::ApprovalResolution;
use easyhub_protocol::JsonValue;
use easyhub_protocol::QuestionAnswer;
use serde_json::Value;

use crate::orch::util::JsStr;
use serde_json::json;

use super::todo::TodoStore;
use crate::orch::ports::CallerFacts;
use crate::orch::util::cancelled;
use crate::orch::util::invalid;
use crate::orch::util::spec_from_def;
use crate::orch::util::text;

pub const ASK_USER_MAX_QUESTIONS: usize = 4;
/// Longest typed answer or composer reply, in UTF-16 code units (as the wire counts them).
pub const ASK_USER_MAX_TEXT: usize = 4000;

// WHY: Caps structured multi-field forms so a runaway model cannot publish an unbounded UI card.
pub const MAX_FORM_FIELDS: usize = 16;

// WHY: Bounds selectable choices per form field to keep cards readable and payload size predictable.
pub const MAX_FIELD_OPTIONS: usize = 24;

// WHY: Bounds field names, labels, placeholders, and option strings to 200 chars each.
pub const MAX_FIELD_TEXT_CHARS: usize = 200;

// WHY: Caps serialized UTF-8 form bytes at 16 KiB so IM/desktop fallback renders stay within channel limits.
pub const MAX_FORM_SERIALIZED_BYTES: usize = 16_384;

// WHY: Field names colliding with JS Object.prototype members corrupt plain-object form state in the renderer.
pub const RESERVED_FIELD_NAMES: [&str; 13] = [
    "__proto__",
    "constructor",
    "prototype",
    "toString",
    "toLocaleString",
    "valueOf",
    "hasOwnProperty",
    "isPrototypeOf",
    "propertyIsEnumerable",
    "__defineGetter__",
    "__defineSetter__",
    "__lookupGetter__",
    "__lookupSetter__",
];

/// Who requested cancelling an open `ask_user` card.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AskUserCancelInitiator {
    User,
    Model,
    SessionDelete,
}

/// Blocks model-initiated cancellation of open `ask_user` cards; only the user or session
/// deletion may close a waiting question card.
pub fn can_cancel_ask_user(initiator: AskUserCancelInitiator) -> bool {
    !matches!(initiator, AskUserCancelInitiator::Model)
}

/// Supported input kinds for optional multi-field `ask_user` forms.
#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FormFieldType {
    Text,
    Textarea,
    Number,
    Select,
    MultiSelect,
    Checkbox,
    Date,
}

impl FormFieldType {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "text" => Some(Self::Text),
            "textarea" => Some(Self::Textarea),
            "number" => Some(Self::Number),
            "select" => Some(Self::Select),
            "multi_select" => Some(Self::MultiSelect),
            "checkbox" => Some(Self::Checkbox),
            "date" => Some(Self::Date),
            _ => None,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Textarea => "textarea",
            Self::Number => "number",
            Self::Select => "select",
            Self::MultiSelect => "multi_select",
            Self::Checkbox => "checkbox",
            Self::Date => "date",
        }
    }

    pub const fn requires_options(self) -> bool {
        match self {
            Self::Select | Self::MultiSelect => true,
            Self::Text | Self::Textarea | Self::Number | Self::Checkbox | Self::Date => false,
        }
    }
}

#[derive(Clone, PartialEq, Eq, Debug, serde::Serialize)]
pub struct FormFieldOption {
    pub id: String,
    pub label: String,
    pub value: String,
}

#[derive(Clone, PartialEq, Eq, Debug, serde::Serialize)]
pub struct FormField {
    pub name: String,
    pub label: String,
    #[serde(rename = "type")]
    pub field_type: FormFieldType,
    pub required: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<FormFieldOption>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub placeholder: Option<String>,
}

/// Validates optional multi-field `ask_user.fields` atomically (fail-closed on any bound or reserved-key violation).
pub fn validate_fields(raw: &Value) -> Result<Vec<FormField>, String> {
    let Some(items) = raw.as_array() else {
        return Err("ask_user fields must be an array".to_owned());
    };
    if items.is_empty() || items.len() > MAX_FORM_FIELDS {
        return Err(format!("ask_user fields requires 1-{MAX_FORM_FIELDS} fields"));
    }
    let mut seen_names = HashSet::with_capacity(items.len());
    let mut out = Vec::with_capacity(items.len());
    for (idx, item) in items.iter().enumerate() {
        let at = format!("ask_user field {}", idx + 1);
        let Some(obj) = item.as_object() else {
            return Err(format!("{at} must be an object"));
        };
        if obj.keys().any(|k| !matches!(k.as_str(), "name" | "label" | "type" | "required" | "options" | "placeholder")) {
            return Err(format!("{at} contains an unsupported property"));
        }
        let Some(raw_name) = nonblank(obj.get("name")) else {
            return Err(format!("{at} needs a non-empty name"));
        };
        let name = raw_name.js_trim().to_owned();
        if name.chars().count() > MAX_FIELD_TEXT_CHARS {
            return Err(format!("{at} name exceeds {MAX_FIELD_TEXT_CHARS} characters"));
        }
        if RESERVED_FIELD_NAMES.contains(&name.as_str()) {
            return Err(format!("{at} uses reserved field name \"{name}\""));
        }
        if !seen_names.insert(name.clone()) {
            return Err(format!("{at} duplicates field name \"{name}\""));
        }
        let label = match obj.get("label") {
            None | Some(Value::Null) => name.clone(),
            Some(v) => {
                let Some(s) = nonblank(Some(v)) else {
                    return Err(format!("{at} label must be a non-empty string"));
                };
                let trimmed = s.js_trim().to_owned();
                if trimmed.chars().count() > MAX_FIELD_TEXT_CHARS {
                    return Err(format!("{at} label exceeds {MAX_FIELD_TEXT_CHARS} characters"));
                }
                trimmed
            }
        };
        let field_type = match obj.get("type") {
            None | Some(Value::Null) => FormFieldType::Text,
            Some(Value::String(raw_type)) => {
                FormFieldType::parse(raw_type.js_trim()).ok_or_else(|| format!("{at} has unsupported field type \"{raw_type}\""))?
            }
            Some(_) => return Err(format!("{at} type must be a string")),
        };
        let required = match obj.get("required") {
            None | Some(Value::Null) => false,
            Some(Value::Bool(b)) => *b,
            Some(_) => return Err(format!("{at} required must be a boolean")),
        };
        let options = match obj.get("options") {
            None | Some(Value::Null) => {
                if field_type.requires_options() {
                    return Err(format!("{at} of type {} requires 1-{MAX_FIELD_OPTIONS} options", field_type.as_str()));
                }
                Vec::new()
            }
            Some(Value::Array(arr)) => {
                if !field_type.requires_options() {
                    return Err(format!("{at} of type {} does not take options", field_type.as_str()));
                }
                if arr.is_empty() || arr.len() > MAX_FIELD_OPTIONS {
                    return Err(format!("{at} requires 1-{MAX_FIELD_OPTIONS} options"));
                }
                let mut seen_opts = HashSet::with_capacity(arr.len());
                let mut parsed = Vec::with_capacity(arr.len());
                for (opt_idx, opt) in arr.iter().enumerate() {
                    let Some(text) = nonblank(Some(opt)) else {
                        return Err(format!("{at} option {} must be a non-empty string", opt_idx + 1));
                    };
                    let trimmed = text.js_trim().to_owned();
                    if trimmed.chars().count() > MAX_FIELD_TEXT_CHARS {
                        return Err(format!("{at} option exceeds {MAX_FIELD_TEXT_CHARS} characters"));
                    }
                    if !seen_opts.insert(trimmed.clone()) {
                        return Err(format!("{at} has duplicate option \"{trimmed}\""));
                    }
                    parsed.push(FormFieldOption { id: format!("{name}-option-{}", opt_idx + 1), label: trimmed.clone(), value: trimmed });
                }
                parsed
            }
            Some(_) => return Err(format!("{at} options must be an array")),
        };
        let placeholder = match obj.get("placeholder") {
            None | Some(Value::Null) => None,
            Some(Value::String(raw_ph)) => {
                let trimmed = raw_ph.js_trim();
                if trimmed.is_empty() {
                    None
                } else if trimmed.chars().count() > MAX_FIELD_TEXT_CHARS {
                    return Err(format!("{at} placeholder exceeds {MAX_FIELD_TEXT_CHARS} characters"));
                } else {
                    Some(trimmed.to_owned())
                }
            }
            Some(_) => return Err(format!("{at} placeholder must be a string")),
        };
        out.push(FormField { name, label, field_type, required, options, placeholder });
    }
    let serialized_bytes = serde_json::to_vec(&out).map_err(|e| format!("ask_user fields serialization failed: {e}"))?.len();
    if serialized_bytes > MAX_FORM_SERIALIZED_BYTES {
        return Err(format!("ask_user fields serialized size {serialized_bytes} exceeds {MAX_FORM_SERIALIZED_BYTES} bytes"));
    }
    Ok(out)
}

const ASK_USER_DISMISSED: &str = "User closed the questions without answering. Proceed with your best judgment; ask again only if something new depends on it.";
const NO_USER: &str = "No user is available to answer in this session. Proceed with your best judgment and state the choices you made.";
const CONTINUE: &str = "You can now continue with these answers in mind.";

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Question {
    pub question: String,
    pub labels: Vec<String>,
    pub multi_select: bool,
}

fn utf16_len(value: &str) -> usize {
    value.encode_utf16().count()
}

fn nonblank(value: Option<&Value>) -> Option<&str> {
    value.and_then(Value::as_str).filter(|s| !s.js_trim().is_empty())
}

/// Validates the questions of an `ask_user` call with the existing wordings.
pub fn validate_questions(args: &Value) -> Result<Vec<Question>, String> {
    if args.get("handoff").is_some_and(|v| !v.is_null()) {
        return Err("ask_user takes questions only; a page or app step goes to handoff_user".to_owned());
    }
    let questions = match args.get("questions") {
        Some(Value::Array(q)) if (1..=ASK_USER_MAX_QUESTIONS).contains(&q.len()) => q,
        _ => return Err(format!("ask_user requires 1-{ASK_USER_MAX_QUESTIONS} questions")),
    };
    let mut seen_questions = HashSet::new();
    let mut out = Vec::with_capacity(questions.len());
    for (i, q) in questions.iter().enumerate() {
        let at = format!("ask_user question {}", i + 1);
        let Some(q) = q.as_object() else {
            return Err(format!("{at} must be an object"));
        };
        let Some(question) = nonblank(q.get("question")) else {
            return Err(format!("{at} needs question text"));
        };
        match q.get("header").and_then(Value::as_str) {
            Some(h) if !h.js_trim().is_empty() && utf16_len(h) <= 12 => {}
            _ => return Err(format!("{at} needs a header of at most 12 characters")),
        }
        if !seen_questions.insert(question.to_owned()) {
            return Err(format!("{at} duplicates another question text"));
        }
        let options = match q.get("options") {
            Some(Value::Array(o)) if (2..=4).contains(&o.len()) => o,
            _ => return Err(format!("{at} needs 2-4 options")),
        };
        let mut labels = HashSet::new();
        let mut label_list = Vec::with_capacity(options.len());
        for option in options {
            let label = option.get("label").and_then(Value::as_str).filter(|s| !s.js_trim().is_empty());
            let Some(label) = label else {
                return Err(format!("{at} has an option without a label"));
            };
            if utf16_len(label) > 80 {
                return Err(format!("{at} has an option label over 80 characters"));
            }
            let Some(description) = nonblank(option.get("description")) else {
                return Err(format!("{at} option \"{label}\" needs a one-sentence description"));
            };
            if utf16_len(description) > 200 {
                return Err(format!("{at} has an option description over 200 characters"));
            }
            if option.as_object().is_some_and(|o| o.keys().any(|k| k != "label" && k != "description")) {
                return Err(format!("{at}: options take only a label and a description"));
            }
            if !labels.insert(label.to_owned()) {
                return Err(format!("{at} has duplicate option label \"{label}\""));
            }
            label_list.push(label.to_owned());
        }
        match q.get("recommended") {
            None | Some(Value::Null) => {}
            Some(r) => {
                let ok = r.as_u64().is_some_and(|i| (i as usize) < options.len());
                if !ok {
                    return Err(format!("{at} recommended must be an index below {}", options.len()));
                }
            }
        }
        out.push(Question { question: question.to_owned(), labels: label_list, multi_select: q.get("multi_select").and_then(Value::as_bool) == Some(true) });
    }
    Ok(out)
}

#[derive(Clone, PartialEq, Eq, Debug)]
struct Answer {
    selected: Vec<String>,
    text: String,
}

/// Wire answers aligned with the questions; invalid entries become `None`.
fn normalize_answers(answers: &[Option<QuestionAnswer>], questions: &[Question]) -> Vec<Option<Answer>> {
    questions
        .iter()
        .enumerate()
        .map(|(i, q)| {
            let entry = answers.get(i)?.as_ref()?;
            if !entry.selected.iter().all(|l| q.labels.contains(l)) {
                return None;
            }
            if entry.text.as_deref().is_some_and(|t| utf16_len(t) > ASK_USER_MAX_TEXT) {
                return None;
            }
            let selected: Vec<String> = if q.multi_select {
                let mut seen = HashSet::new();
                entry.selected.iter().filter(|l| seen.insert((*l).clone())).cloned().collect()
            } else {
                entry.selected.iter().take(1).cloned().collect()
            };
            let text = entry.text.as_deref().map(str::trim).unwrap_or_default().to_owned();
            (!selected.is_empty() || !text.is_empty()).then_some(Answer { selected, text })
        })
        .collect()
}

fn quote(text: &str) -> String {
    serde_json::to_string(text).expect("strings serialize")
}

fn format_answers_body(questions: &[Question], answers: &[Option<Answer>]) -> String {
    let parts: Vec<String> = questions
        .iter()
        .zip(answers)
        .map(|(q, a)| match a {
            None => format!("{}=(no answer)", quote(&q.question)),
            Some(a) => {
                let picked = if a.selected.is_empty() { String::new() } else { quote(&a.selected.join(", ")) };
                let typed = if a.text.is_empty() { String::new() } else { format!("{} (typed)", quote(&a.text)) };
                let joined = [picked, typed].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" + ");
                format!("{}={joined}", quote(&q.question))
            }
        })
        .collect();
    format!("User has answered your questions: {}.", parts.join("; "))
}

/// The text of an `ask_user` call for the user's decision: the answers, or the dismissal.
pub fn result_text(questions: &[Question], resolution: &ApprovalResolution) -> String {
    result_text_with_fields(questions, &[], resolution)
}

/// Formats answers for `questions` and/or multi-field `fields` forms from `resolution`.
pub fn result_text_with_fields(questions: &[Question], fields: &[FormField], resolution: &ApprovalResolution) -> String {
    let ApprovalResolution::Decided { decision, .. } = resolution else {
        return ASK_USER_DISMISSED.to_owned();
    };
    if !decision.approved {
        return ASK_USER_DISMISSED.to_owned();
    }
    let answers = normalize_answers(decision.answers.as_deref().unwrap_or_default(), questions);
    let reply = decision.reply.as_deref().filter(|r| utf16_len(r) <= ASK_USER_MAX_TEXT).map(str::trim).unwrap_or_default();
    let has_answers = answers.iter().any(Option::is_some);
    let form_summary = format_form_answers(fields, decision.edited_args.as_ref());

    let mut segments = Vec::new();
    if !reply.is_empty() {
        segments.push(format!("User replied in chat: {}.", quote(reply)));
    }
    if has_answers {
        segments.push(format_answers_body(questions, &answers));
    }
    if let Some(summary) = form_summary {
        segments.push(summary);
    }
    if segments.is_empty() {
        return ASK_USER_DISMISSED.to_owned();
    }
    format!("{} {CONTINUE}", segments.join(" "))
}

fn format_form_answers(fields: &[FormField], edited: Option<&std::collections::BTreeMap<String, String>>) -> Option<String> {
    if fields.is_empty() {
        return None;
    }
    let map = edited?;
    let mut parts = Vec::new();
    for field in fields {
        let Some(raw) = map.get(&field.name) else {
            continue;
        };
        if utf16_len(raw) > ASK_USER_MAX_TEXT {
            continue;
        }
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        parts.push(format!("{}={}", quote(&field.name), quote(trimmed)));
    }
    (!parts.is_empty()).then(|| format!("User submitted form values: {}.", parts.join("; ")))
}

pub struct AskUserTool {
    spec: ToolSpec,
    facts: Arc<dyn CallerFacts>,
    todos: Arc<dyn TodoStore>,
}

impl AskUserTool {
    pub fn new(facts: Arc<dyn CallerFacts>, todos: Arc<dyn TodoStore>) -> Self {
        Self { spec: spec_from_def(include_str!("defs/ask_user.json"), false, &[]), facts, todos }
    }
}

#[async_trait]
impl Tool for AskUserTool {
    fn spec(&self) -> &ToolSpec {
        &self.spec
    }

    async fn call(&self, ctx: &ToolContext, args: JsonValue) -> ToolOutcome {
        if args.get("handoff").is_some_and(|v| !v.is_null()) {
            return Err(invalid("questions", "ask_user takes questions only; a page or app step goes to handoff_user"));
        }
        let has_questions = args.get("questions").is_some_and(|v| !v.is_null());
        let has_fields = args.get("fields").is_some_and(|v| !v.is_null());
        let questions = if has_questions || !has_fields { validate_questions(&args).map_err(|m| invalid("questions", m))? } else { Vec::new() };
        let fields = if has_fields { validate_fields(&args["fields"]).map_err(|m| invalid("fields", m))? } else { Vec::new() };
        if !self.facts.user_available(&ctx.thread_id).await {
            return text(NO_USER);
        }
        let payload = if fields.is_empty() {
            json!({ "questions": args["questions"] })
        } else if questions.is_empty() {
            json!({ "fields": fields })
        } else {
            json!({ "questions": args["questions"], "fields": fields })
        };
        let ask = ApprovalAsk {
            kind: ApprovalKind::UserInput,
            call_id: Some(ctx.call_id.clone()),
            tool: Some("ask_user".to_owned()),
            action_kind: None,
            reason: None,
            payload,
            remember: Vec::new(),
            expires_after: None,
        };
        let resolution = ctx.approvals.request(ask).await;
        if matches!(resolution, ApprovalResolution::Cancelled { .. } | ApprovalResolution::Interrupted { .. }) {
            return Err(cancelled());
        }
        // No approval surface: Node's `ask_user` without a hook (`ask-user-tool.mjs:243`).
        if matches!(resolution, ApprovalResolution::Unavailable { .. }) {
            return text(NO_USER);
        }
        // A question left unanswered: the turn may end waiting on the user.
        let result = result_text_with_fields(&questions, &fields, &resolution);
        if result == ASK_USER_DISMISSED {
            self.todos.note_user_wait(&ctx.thread_id);
        }
        text(result)
    }
}

#[cfg(test)]
mod tests {
    use easyhub_protocol::ConnectionKind;
    use easyhub_protocol::ToolApprovalDecision;

    use super::*;

    fn questions() -> Vec<Question> {
        validate_questions(&json!({"questions":[
            {"question":"Pick \"one\"","header":"Pick","options":[
                {"label":"A","description":"first"},{"label":"B","description":"second"}]},
            {"question":"Many","header":"Many","multi_select":true,"options":[
                {"label":"X","description":"x"},{"label":"Y","description":"y"}]}
        ]}))
        .expect("valid")
    }

    fn decided(decision: ToolApprovalDecision) -> ApprovalResolution {
        ApprovalResolution::Decided { decision, device: "d".into(), connection_kind: ConnectionKind::Desktop, at: 0 }
    }

    fn decision(approved: bool) -> ToolApprovalDecision {
        ToolApprovalDecision { approved, reason: None, answers: None, reply: None, response: None, edited_args: None, remember: None, scope: None }
    }

    #[test]
    fn answers_are_quoted_and_typed_text_stays_apart() {
        let mut d = decision(true);
        d.answers = Some(vec![
            Some(QuestionAnswer { selected: vec!["A".into()], text: None }),
            Some(QuestionAnswer { selected: vec!["X".into(), "X".into(), "Y".into()], text: Some(" more ".into()) }),
        ]);
        assert_eq!(
            result_text(&questions(), &decided(d)),
            "User has answered your questions: \"Pick \\\"one\\\"\"=\"A\"; \"Many\"=\"X, Y\" + \"more\" (typed). You can now continue with these answers in mind."
        );
    }

    #[test]
    fn invalid_entries_and_dismissals_read_as_no_answer() {
        let mut d = decision(true);
        d.answers = Some(vec![Some(QuestionAnswer { selected: vec!["nope".into()], text: None }), None]);
        assert_eq!(result_text(&questions(), &decided(d.clone())), ASK_USER_DISMISSED);
        d.reply = Some("  go on ".into());
        assert_eq!(result_text(&questions(), &decided(d)), "User replied in chat: \"go on\". You can now continue with these answers in mind.");
        assert_eq!(result_text(&questions(), &decided(decision(false))), ASK_USER_DISMISSED);
        assert_eq!(result_text(&questions(), &ApprovalResolution::TimedOut { at: 1 }), ASK_USER_DISMISSED);
    }

    #[test]
    fn validation_reports_the_existing_wordings() {
        assert_eq!(validate_questions(&json!({})).unwrap_err(), "ask_user requires 1-4 questions");
        assert_eq!(
            validate_questions(&json!({"questions":[{"question":"q","header":"h","options":[
                {"label":"A","description":"d"},{"label":"A","description":"d"}]}]}))
            .unwrap_err(),
            "ask_user question 1 has duplicate option label \"A\""
        );
        assert_eq!(
            validate_questions(&json!({"handoff":{},"questions":[]})).unwrap_err(),
            "ask_user takes questions only; a page or app step goes to handoff_user"
        );
    }

    #[test]
    fn fields_validation_accepts_all_seven_types_and_blocks_reserved_keys_and_bounds() {
        let all_seven = json!([
            {"name": "full_name", "label": "Full Name", "type": "text", "required": true, "placeholder": "Ada"},
            {"name": "bio", "type": "textarea"},
            {"name": "count", "type": "number"},
            {"name": "env", "type": "select", "options": ["dev", "prod"]},
            {"name": "regions", "type": "multi_select", "options": ["us", "eu", "ap"]},
            {"name": "agree", "type": "checkbox"},
            {"name": "due", "type": "date"}
        ]);
        let parsed = validate_fields(&all_seven).expect("all 7 field types valid");
        assert_eq!(parsed.len(), 7);
        assert_eq!(parsed[0].field_type, FormFieldType::Text);
        assert_eq!(parsed[3].options.len(), 2);
        assert_eq!(parsed[4].field_type, FormFieldType::MultiSelect);

        // Every JS Object.prototype reserved key is rejected.
        for reserved in RESERVED_FIELD_NAMES {
            let err = validate_fields(&json!([{"name": reserved, "type": "text"}])).unwrap_err();
            assert!(err.contains("reserved field name"), "expected rejection for {reserved}, got {err}");
        }

        // Exceeding MAX_FORM_FIELDS (16) fails closed.
        let too_many: Vec<Value> = (0..=MAX_FORM_FIELDS).map(|i| json!({"name": format!("f{i}")})).collect();
        assert!(validate_fields(&Value::Array(too_many)).unwrap_err().contains("1-16"));

        // Exceeding MAX_FIELD_OPTIONS (24) fails closed.
        let too_many_opts: Vec<Value> = (0..=MAX_FIELD_OPTIONS).map(|i| json!(format!("opt-{i}"))).collect();
        assert!(validate_fields(&json!([{"name": "pick", "type": "select", "options": too_many_opts}])).unwrap_err().contains("1-24"));

        // Exceeding MAX_FIELD_TEXT_CHARS (200) fails closed.
        let long_name = "a".repeat(MAX_FIELD_TEXT_CHARS + 1);
        assert!(validate_fields(&json!([{"name": long_name}])).unwrap_err().contains("200"));

        // Exceeding MAX_FORM_SERIALIZED_BYTES (16 KiB) fails closed even when per-field caps pass.
        let big_opt = "x".repeat(MAX_FIELD_TEXT_CHARS);
        let opts: Vec<Value> = (0..MAX_FIELD_OPTIONS).map(|i| json!(format!("{i:02}{}", &big_opt[2..]))).collect();
        let big_form: Vec<Value> = (0..4).map(|i| json!({"name": format!("f{i}"), "type": "multi_select", "options": opts})).collect();
        assert!(validate_fields(&Value::Array(big_form)).unwrap_err().contains("16384"));

        // Form answers supplied via edited_args only accept declared field keys and format cleanly.
        let mut form_decision = decision(true);
        let mut submitted = std::collections::BTreeMap::new();
        submitted.insert("full_name".to_owned(), "Ada Lovelace".to_owned());
        submitted.insert("env".to_owned(), "prod".to_owned());
        submitted.insert("undeclared".to_owned(), "ignored".to_owned());
        form_decision.edited_args = Some(submitted);
        let out = result_text_with_fields(&[], &parsed, &decided(form_decision.clone()));
        assert!(out.contains("\"full_name\"=\"Ada Lovelace\""));
        assert!(out.contains("\"env\"=\"prod\""));
        assert!(!out.contains("undeclared"));
        assert!(out.ends_with(CONTINUE));

        // Simultaneous questions + fields: form values MUST precede the trailing CONTINUE guidance.
        form_decision.answers = Some(vec![Some(QuestionAnswer { selected: vec!["A".into()], text: None }), None]);
        let combined = result_text_with_fields(&questions(), &parsed, &decided(form_decision));
        let q_idx = combined.find("User has answered your questions:").expect("questions section");
        let f_idx = combined.find("User submitted form values:").expect("form section");
        let c_idx = combined.find(CONTINUE).expect("continue guidance");
        assert!(q_idx < f_idx && f_idx < c_idx, "unexpected ordering: {combined}");
        assert!(combined.ends_with(CONTINUE));
    }

    #[test]
    fn model_cannot_cancel_open_ask_user_cards() {
        assert!(!can_cancel_ask_user(AskUserCancelInitiator::Model));
        assert!(can_cancel_ask_user(AskUserCancelInitiator::User));
        assert!(can_cancel_ask_user(AskUserCancelInitiator::SessionDelete));
    }
}
