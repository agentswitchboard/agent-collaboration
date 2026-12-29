DELETE FROM rex_pane_bindings
WHERE binding_id IN (
    SELECT binding_id
    FROM rex_pane_bindings
    WHERE binding_id != ?
    ORDER BY updated_at DESC, binding_id DESC
    LIMIT -1 OFFSET ?
)
