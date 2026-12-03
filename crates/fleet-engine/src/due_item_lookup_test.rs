use super::*;

#[test]
fn the_occurrence_lookup_fits_the_due_table() {
    macro_rules! check {
        ($file:literal, $($arg:expr),+) => {
            sqlx::query_file_as!(StoredDueOccurrence, $file, $($arg),+)
        };
    }
    let _ = due_item_occurrence_query!(check, "s4a_wake".to_owned(), "subject".to_owned());
}
