mod permission_translation;
mod question_translation;
pub(crate) mod reply_slots;
mod server_requests;

fn clip(text: String, maximum: usize) -> String {
    if text.chars().nth(maximum).is_none() {
        return text;
    }
    let mut kept: String = text.chars().take(maximum.saturating_sub(1)).collect();
    kept.push('…');
    kept
}
