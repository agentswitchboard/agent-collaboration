use super::{
    ApprovalLookup, ApprovalReadRecord, ApprovalStoreTransaction, ApprovalVisibility,
    ApprovalWorkspaceScope, EngineTime, Statement, StoreFailure, checked_lookup, corrupt,
    load_admitted_request, only_row,
};

pub(super) async fn read_visible_page(
    transaction: &mut impl ApprovalStoreTransaction,
    observe_expired: Option<Statement>,
    select_visible: Statement,
    at: EngineTime,
    limit: usize,
    scope: Option<&ApprovalWorkspaceScope>,
) -> Result<Vec<ApprovalReadRecord>, StoreFailure> {
    if let Some(statement) = observe_expired
        && let expired = transaction.read_approval_statement(statement).await?
        && let Some(row) = only_row(&expired)?
        && matches!(
            checked_lookup(&expired, row, scope)?
                .observe(transaction, at)
                .await?,
            ApprovalVisibility::BeforeCutoff(_)
        )
    {
        return Err(corrupt("approval_requests.expired_page"));
    }
    let result = transaction.read_approval_statement(select_visible).await?;
    if result.rows.len() > limit {
        return Err(corrupt("approval_requests.selection_limit"));
    }
    let mut records = Vec::with_capacity(result.rows.len());
    for cells in &result.rows {
        let lookup = match ApprovalLookup::from_row(&result, cells) {
            Ok(lookup) => lookup,
            Err(StoreFailure::Corrupt { reason }) => {
                tracing::warn!(
                    ?reason,
                    message = "skipping corrupt approval display lookup"
                );
                continue;
            }
            Err(error) => return Err(error),
        };
        if scope.is_some_and(|scope| !scope.permits_machine(lookup.machine_id())) {
            return Err(corrupt("approval_requests.machine_id"));
        }
        match lookup.observe(transaction, at).await? {
            ApprovalVisibility::BeforeCutoff(lookup) => {
                match load_admitted_request(transaction, lookup).await {
                    Ok(record) => records.push(record),
                    Err(StoreFailure::Corrupt { reason }) => {
                        tracing::warn!(?reason, message = "skipping corrupt approval display row")
                    }
                    Err(error) => return Err(error),
                }
            }
            ApprovalVisibility::PastCutoff(_) => {
                return Err(corrupt("approval_requests.visible_page"));
            }
        }
    }
    Ok(records)
}
