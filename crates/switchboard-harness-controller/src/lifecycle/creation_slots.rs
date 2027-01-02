use super::Mutex;
pub(super) fn take<T>(value: &Mutex<Option<T>>) -> Option<T> {
    value
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .take()
}

pub(super) fn save<T>(value: &Mutex<Option<T>>, result: Option<T>) {
    *value
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = result;
}
