DELETE
FROM approval_grant_lease_activations
WHERE activation_id IN
(SELECT activation_id
FROM approval_grant_lease_activations
WHERE approval_grant_lease_id=?
LIMIT 64)
