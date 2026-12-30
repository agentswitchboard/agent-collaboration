SELECT CAST(item.key AS INTEGER) AS "position!: i64"
FROM json_each(?) AS item
CROSS JOIN ephemeral_side_sessions AS side
WHERE side.service_id = json_extract(item.value, '$[0]')
  AND side.endpoint_id = json_extract(item.value, '$[1]')
  AND side.child_session_id = json_extract(item.value, '$[2]')
  AND side.state <> 'kept'
