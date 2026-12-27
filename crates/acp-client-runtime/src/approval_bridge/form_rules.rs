//! Plain-English rule/default descriptions and Mac-side answer validation for ACP forms.

use agent_client_protocol::schema::v1::{
    BooleanPropertySchema, IntegerPropertySchema, MultiSelectPropertySchema, NumberPropertySchema,
    StringFormat, StringPropertySchema,
};
use approval_request_protocol::{Description, QuestionNumber};
use serde_json::Value;
use switchboard_approval_ports::{UncarriableAsk, UncarriableShape};

use super::form_decimal::{ExactDecimal, NumberEncodeError};

/// Text field constraints stored in the reply table and checked on Mac when the answer returns.
/// `format` and patterns unsupported by the `regex` crate are intentionally not checked here.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(super) struct TextRules {
    pub(super) min_length: Option<u32>,
    pub(super) max_length: Option<u32>,
    pub(super) pattern: Option<String>,
}

/// Number/integer field constraints stored in the reply table and checked on Mac when the answer returns.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct NumberRules {
    pub(super) is_integer: bool,
    pub(super) minimum: Option<ExactDecimal>,
    pub(super) maximum: Option<ExactDecimal>,
}

pub(super) fn append_field_notes(
    base: Option<String>,
    notes: &[String],
) -> Result<Option<Description>, UncarriableAsk> {
    if notes.is_empty() {
        return base
            .map(Description::new)
            .transpose()
            .map_err(|_| UncarriableAsk::InvalidOffer(UncarriableShape::UnsupportedShape));
    }
    let mut combined = base.unwrap_or_default();
    for note in notes {
        if !combined.is_empty() && !combined.ends_with('\n') {
            combined.push('\n');
        }
        combined.push_str(note);
    }
    Description::new(combined)
        .map(Some)
        .map_err(|_| UncarriableAsk::InvalidOffer(UncarriableShape::UnsupportedShape))
}

/// How a field's declared default should be described to the person.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum DefaultPresentation {
    /// Optional field with a valid default: the Mac fills it in when left empty.
    FillIfEmpty,
    /// Required field, or default that breaks the field's own rules / names an unoffered choice.
    SuggestOnly,
}

impl DefaultPresentation {
    const fn prefix(self) -> &'static str {
        match self {
            Self::FillIfEmpty => "If you leave it empty:",
            Self::SuggestOnly => "The agent suggests:",
        }
    }
}

#[must_use]
pub(super) fn format_number_rules(
    is_integer: bool,
    minimum: Option<&ExactDecimal>,
    maximum: Option<&ExactDecimal>,
    default: Option<(&ExactDecimal, DefaultPresentation)>,
) -> Vec<String> {
    let mut notes = Vec::new();
    if is_integer {
        notes.push("A whole number.".to_owned());
    }
    match (minimum, maximum) {
        (Some(min), Some(max)) => notes.push(format!("Between {min} and {max}.")),
        (Some(min), None) => notes.push(format!("At least {min}.")),
        (None, Some(max)) => notes.push(format!("At most {max}.")),
        (None, None) => {}
    }
    if let Some((default, presentation)) = default {
        notes.push(format!("{} {default}.", presentation.prefix()));
    }
    notes
}

#[must_use]
pub(super) fn format_string_rules(
    min_length: Option<u32>,
    max_length: Option<u32>,
    pattern: Option<&str>,
    format: Option<StringFormat>,
    default: Option<(&str, DefaultPresentation)>,
) -> Vec<String> {
    let mut notes = Vec::new();
    match (min_length, max_length) {
        (Some(min), Some(max)) => {
            notes.push(format!("At least {min} and at most {max} characters."));
        }
        (Some(min), None) => {
            notes.push(format!("At least {min} {}.", char_word(min)));
        }
        (None, Some(max)) => {
            notes.push(format!("At most {max} {}.", char_word(max)));
        }
        (None, None) => {}
    }
    if let Some(pattern) = pattern {
        notes.push(format!("Must match: `{pattern}`."));
    }
    if let Some(format) = format {
        notes.push(format_string_format(format));
    }
    if let Some((default, presentation)) = default {
        notes.push(format_string_default(default, presentation));
    }
    notes
}

#[must_use]
pub(super) fn format_choice_rules(
    min_length: Option<u32>,
    max_length: Option<u32>,
    pattern: Option<&str>,
    format: Option<StringFormat>,
    default: Option<(&str, DefaultPresentation)>,
    option_values: &[String],
    option_titles: &[String],
) -> Vec<String> {
    let mut notes = format_string_rules(min_length, max_length, pattern, format, None);
    if let Some((default, presentation)) = default {
        let display = option_values
            .iter()
            .zip(option_titles.iter())
            .find(|(value, _)| value.as_str() == default)
            .map(|(_, title)| title.as_str())
            .filter(|title| !title.trim().is_empty())
            .unwrap_or(default);
        notes.push(format_string_default(display, presentation));
    }
    notes
}

#[must_use]
pub(super) fn format_boolean_default(default: Option<(bool, DefaultPresentation)>) -> Vec<String> {
    match default {
        Some((value, presentation)) => vec![format!("{} {value}.", presentation.prefix())],
        None => Vec::new(),
    }
}

#[must_use]
pub(super) fn format_multi_choice_default(
    default: Option<(&[String], DefaultPresentation)>,
    option_values: &[String],
    option_titles: &[String],
) -> Vec<String> {
    let Some((defaults, presentation)) = default else {
        return Vec::new();
    };
    if defaults.is_empty() {
        return vec![format!("{} none.", presentation.prefix())];
    }
    let display: Vec<&str> = defaults
        .iter()
        .map(|entry| {
            option_values
                .iter()
                .zip(option_titles.iter())
                .find(|(value, _)| value.as_str() == entry.as_str())
                .map(|(_, title)| title.as_str())
                .filter(|title| !title.trim().is_empty())
                .unwrap_or(entry.as_str())
        })
        .collect();
    vec![format!("{} {}.", presentation.prefix(), display.join(", "))]
}

fn format_string_format(format: StringFormat) -> String {
    match format {
        StringFormat::Email => "An email address.".to_owned(),
        StringFormat::Uri => "A URL or URI, such as https://example.com.".to_owned(),
        StringFormat::Date => "A date, such as 2026-12-27.".to_owned(),
        StringFormat::DateTime => "A date and time, such as 2026-12-27T12:00:00Z.".to_owned(),
        other => serde_json::to_value(other)
            .ok()
            .and_then(|value| value.as_str().map(|name| format!("Format: {name}.")))
            .unwrap_or_else(|| "A formatted value.".to_owned()),
    }
}

fn format_string_default(default: &str, presentation: DefaultPresentation) -> String {
    if default.is_empty() {
        format!("{} \"\".", presentation.prefix())
    } else {
        format!("{} {default}.", presentation.prefix())
    }
}

/// Returns `true` when `decimal` satisfies `rules` (integer requirement and range).
#[must_use]
pub(super) fn number_fits_rules(decimal: &ExactDecimal, rules: &NumberRules) -> bool {
    if rules.is_integer && !decimal.is_whole() {
        return false;
    }
    if rules.minimum.as_ref().is_some_and(|min| decimal < min) {
        return false;
    }
    if rules.maximum.as_ref().is_some_and(|max| decimal > max) {
        return false;
    }
    true
}

#[must_use]
pub(super) const fn default_presentation(fill_value: &Option<Value>) -> DefaultPresentation {
    if fill_value.is_some() {
        DefaultPresentation::FillIfEmpty
    } else {
        DefaultPresentation::SuggestOnly
    }
}

#[must_use]
pub(super) fn resolve_number_default(
    is_required: bool,
    default: Option<&ExactDecimal>,
    rules: &NumberRules,
) -> Option<Value> {
    if is_required {
        return None;
    }
    default.and_then(|def| {
        number_fits_rules(def, rules)
            .then(|| def.to_json_number(&def.to_string(), false).ok())
            .flatten()
            .map(Value::Number)
    })
}

#[must_use]
pub(super) fn resolve_integer_default(
    is_required: bool,
    default: Option<i64>,
    rules: &NumberRules,
) -> Option<Value> {
    if is_required {
        return None;
    }
    default.and_then(|raw| {
        let dec = ExactDecimal::from_i64(raw);
        number_fits_rules(&dec, rules).then(|| Value::Number(serde_json::Number::from(raw)))
    })
}

#[must_use]
pub(super) fn resolve_choice_default(
    is_required: bool,
    label: &str,
    default: Option<&str>,
    option_values: &[String],
    rules: &TextRules,
) -> Option<Value> {
    if is_required {
        return None;
    }
    default.and_then(|def| {
        (option_values.iter().any(|v| v == def) && check_text_answer(label, rules, def).is_ok())
            .then(|| Value::String(def.to_owned()))
    })
}

#[must_use]
pub(super) fn resolve_text_default(
    is_required: bool,
    label: &str,
    default: Option<&str>,
    rules: &TextRules,
) -> Option<Value> {
    if is_required {
        return None;
    }
    default.and_then(|def| {
        check_text_answer(label, rules, def)
            .is_ok()
            .then(|| Value::String(def.to_owned()))
    })
}

#[must_use]
pub(super) fn resolve_multi_choice_default(
    is_required: bool,
    default: Option<&[String]>,
    option_values: &[String],
    min_count: usize,
    max_count: usize,
) -> Option<Value> {
    if is_required {
        return None;
    }
    default.and_then(|defaults| {
        let mut seen = std::collections::BTreeSet::new();
        let all_valid = defaults.len() >= min_count
            && defaults.len() <= max_count
            && defaults.iter().all(|item| {
                seen.insert(item.as_str()) && option_values.iter().any(|opt| opt == item)
            });
        all_valid.then(|| Value::Array(defaults.iter().cloned().map(Value::String).collect()))
    })
}

const fn char_word(count: u32) -> &'static str {
    if count == 1 {
        "character"
    } else {
        "characters"
    }
}

/// Checks a person's `QuestionNumber` answer against `rules` using exact decimal arithmetic,
/// returning either the JSON number value or the human-readable rule violation naming the answer.
pub(super) fn check_number_answer(
    label: &str,
    rules: &NumberRules,
    raw: &QuestionNumber,
) -> Result<Value, String> {
    let spelling = raw.as_str();
    let Some(decimal) = ExactDecimal::parse(spelling) else {
        return Err(format!(
            "The answer to \"{label}\" was {spelling}. The form requires a valid number."
        ));
    };
    if rules.is_integer && !decimal.is_whole() {
        let requirement = match (&rules.minimum, &rules.maximum) {
            (Some(min), Some(max)) => format!("a whole number between {min} and {max}"),
            (Some(min), None) => format!("a whole number, at least {min}"),
            (None, Some(max)) => format!("a whole number, at most {max}"),
            (None, None) => "a whole number".to_owned(),
        };
        return Err(format!(
            "The answer to \"{label}\" was {spelling}. The form requires {requirement}."
        ));
    }
    let below_min = rules.minimum.as_ref().is_some_and(|min| &decimal < min);
    let above_max = rules.maximum.as_ref().is_some_and(|max| &decimal > max);
    if below_min || above_max {
        let range = match (&rules.minimum, &rules.maximum) {
            (Some(min), Some(max)) => format!("allows {min} to {max}"),
            (Some(min), None) => format!("allows at least {min}"),
            (None, Some(max)) => format!("allows at most {max}"),
            (None, None) => "requires a number in range".to_owned(),
        };
        return Err(format!(
            "The answer to \"{label}\" was {spelling}. The form {range}."
        ));
    }
    match decimal.to_json_number(spelling, rules.is_integer) {
        Ok(number) => Ok(Value::Number(number)),
        Err(NumberEncodeError::IntegerOutOfRange) => Err(format!(
            "The answer to \"{label}\" was {spelling}. The form allows a whole number between {} and {}.",
            i64::MIN,
            i64::MAX
        )),
        Err(NumberEncodeError::NonFiniteFloat) => Err(format!(
            "The answer to \"{label}\" was {spelling}. The form requires a finite number."
        )),
    }
}

/// Returns `false` when Rust `regex` and JavaScript RegExp can disagree on `pattern`
/// for `value`, so the Mac leaves the pattern unchecked for the agent instead of
/// risking a false refusal.
#[must_use]
pub(super) fn should_check_pattern(pattern: &str, value: &str) -> bool {
    let bytes = pattern.as_bytes();
    let mut idx = 0_usize;
    let mut in_class = false;
    let mut has_shorthand_class = false;
    while let Some(&byte) = bytes.get(idx) {
        if byte == b'\\' {
            let Some(&next) = bytes.get(idx + 1) else {
                return false;
            };
            match next {
                b'<' | b'>' => return false,
                b'w' | b'W' | b'd' | b'D' | b'b' | b'B' | b's' | b'S' => {
                    has_shorthand_class = true;
                }
                _ => {}
            }
            idx += 2;
            continue;
        }
        if in_class {
            match byte {
                b'[' => return false,
                b']' => in_class = false,
                b'&' | b'-' | b'~' if bytes.get(idx + 1) == Some(&byte) => return false,
                _ => {}
            }
        } else if byte == b'[' {
            in_class = true;
        }
        idx += 1;
    }
    if has_shorthand_class && !value.is_ascii() {
        return false;
    }
    true
}

/// Checks a person's string answer against character-length bounds and any `regex`-supported
/// pattern whose semantics match JavaScript RegExp. Format rules, unreadable patterns, and
/// dialect-divergent patterns are left for the agent to check.
pub(super) fn check_text_answer(label: &str, rules: &TextRules, value: &str) -> Result<(), String> {
    let chars = value.chars().count();
    let below_min = rules
        .min_length
        .is_some_and(|min| chars < usize::try_from(min).unwrap_or(usize::MAX));
    let above_max = rules
        .max_length
        .is_some_and(|max| chars > usize::try_from(max).unwrap_or(usize::MAX));
    let length_failed = below_min || above_max;
    let failed_pattern = rules.pattern.as_deref().and_then(|pattern| {
        if !should_check_pattern(pattern, value) {
            return None;
        }
        let compiled = regex::Regex::new(pattern).ok()?;
        (!compiled.is_match(value)).then_some(pattern)
    });
    if !length_failed && failed_pattern.is_none() {
        return Ok(());
    }
    let quoted = serde_json::to_string(value).unwrap_or_else(|_| format!("\"{value}\""));
    let length_clause = if length_failed {
        match (rules.min_length, rules.max_length) {
            (Some(min), Some(max)) => Some(format!("allows {min} to {max} characters")),
            (Some(min), None) => Some(format!("allows at least {min} {}", char_word(min))),
            (None, Some(max)) => Some(format!("allows at most {max} {}", char_word(max))),
            (None, None) => None,
        }
    } else {
        None
    };
    let pattern_clause = failed_pattern.map(|pattern| format!("requires it to match `{pattern}`"));
    let requirement = match (length_clause, pattern_clause) {
        (Some(length), Some(pattern)) => format!("{length} and {pattern}"),
        (Some(length), None) => length,
        (None, Some(pattern)) => pattern,
        (None, None) => "was not met".to_owned(),
    };
    Err(format!(
        "The answer to \"{label}\" was {quoted}. The form {requirement}."
    ))
}

/// Combines all rule violations with any valid sibling answers from the same form so none
/// of the person's words are lost.
#[must_use]
pub(super) fn format_rule_violations(
    violations: &[String],
    other_answers: &[(String, String)],
) -> String {
    let mut detail = violations.join(" ");
    if !other_answers.is_empty() {
        let others: Vec<String> = other_answers
            .iter()
            .map(|(label, value)| format!("\"{label}\" was {value}"))
            .collect();
        if !detail.is_empty() {
            detail.push(' ');
        }
        detail.push_str("Other answers given: ");
        detail.push_str(&others.join("; "));
        detail.push('.');
    }
    detail
}

/// When an ACP form elicitation fails to deserialize into `CreateElicitationRequest`,
/// Serde's untagged-enum fallback often discards the concrete field error. Inspect
/// `requestedSchema.properties` once against the concrete struct each property's `type`
/// names; return the first concrete error as `field "<name>": <error>`, or fall back to
/// the original parse error.
#[must_use]
pub(crate) fn diagnose_unreadable_form(params: &Value, fallback: &serde_json::Error) -> String {
    if let Some(props) = params
        .get("requestedSchema")
        .and_then(|schema| schema.get("properties"))
        .and_then(Value::as_object)
    {
        for (name, prop) in props {
            let err = match prop.get("type").and_then(Value::as_str) {
                Some("string") => {
                    serde_json::from_value::<StringPropertySchema>(prop.clone()).err()
                }
                Some("number") => {
                    serde_json::from_value::<NumberPropertySchema>(prop.clone()).err()
                }
                Some("integer") => {
                    serde_json::from_value::<IntegerPropertySchema>(prop.clone()).err()
                }
                Some("boolean") => {
                    serde_json::from_value::<BooleanPropertySchema>(prop.clone()).err()
                }
                Some("array") => {
                    serde_json::from_value::<MultiSelectPropertySchema>(prop.clone()).err()
                }
                _ => None,
            };
            if let Some(err) = err {
                let reason = err.to_string();
                let reason = reason.trim_end_matches('.');
                return format!("field \"{name}\": {reason}");
            }
        }
    }
    fallback.to_string().trim_end_matches('.').to_owned()
}

#[cfg(test)]
#[path = "form_rules_test.rs"]
mod tests;
