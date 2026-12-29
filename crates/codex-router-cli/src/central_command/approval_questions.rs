use central_person_link_client::approvals::QuestionField;
use std::io::Write;

pub(super) fn write_question_field(
    stdout: &mut impl Write,
    field: &QuestionField,
) -> std::io::Result<()> {
    let (kind, options) = match field {
        QuestionField::Text { .. } => ("text", None),
        QuestionField::Number { .. } => ("number", None),
        QuestionField::Boolean { .. } => ("boolean", None),
        QuestionField::SingleChoice { options, .. } => ("singleChoice", Some(options.as_slice())),
        QuestionField::MultiChoice { selection, .. } => ("multiChoice", Some(selection.options())),
    };
    writeln!(stdout, "Field {}", field.field_id().get())?;
    let requirement = if field.required() {
        "required"
    } else {
        "optional"
    };
    writeln!(
        stdout,
        "  {} ({kind}, {requirement})",
        field.label().as_str().escape_debug()
    )?;
    if let Some(description) = field.description() {
        writeln!(stdout, "  {}", description.as_str().escape_debug())?;
    }
    if let QuestionField::MultiChoice { selection, .. } = field {
        let bounds = selection.counts();
        writeln!(stdout, "  min={} max={}", bounds.start(), bounds.end())?;
    }
    for option in options.unwrap_or_default() {
        writeln!(
            stdout,
            "  Option {}: {}",
            option.option_id.get(),
            option.label.as_str().escape_debug()
        )?;
    }
    Ok(())
}
