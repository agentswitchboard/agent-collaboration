//! Private organization-side KEK rotation routes.
use super::CentralObject;
use fleet_identity_protocol::OrganizationId;
use worker::{Request, Response, Result};

impl CentralObject {
    pub(super) async fn handle_internal_kek_rotation(
        &self,
        organization: OrganizationId,
        mut request: Request,
    ) -> Result<Response> {
        use crate::fleet_registry_object::{WorkerFleetRegistry, load_kek_document_from_env};
        use crate::runtime_crypto::{WorkerMlDsa65, WorkerSeedKeyWrap};
        use collaboration_central_core::org_kek_fence::{
            install_org_commit_floor, rewrap_org_signing_keys, sync_org_floor_from_ledger,
        };
        use collaboration_central_core::ticket_key_envelope::KekId;

        if request.method() != worker::Method::Post {
            return Response::error("expected POST", 405);
        }
        let store = match self.synced_custody_store(&organization).await {
            Ok(store) => store,
            Err(_) => return Response::error("kek floor sync unavailable", 503),
        };
        let ledger = WorkerFleetRegistry::new(self.env.clone());
        match request.path().as_str() {
            "/internal/kek-rotation/sync-floor" => {
                let res = sync_org_floor_from_ledger(
                    &store,
                    &ledger,
                    &organization,
                    &self.clock,
                    &*self.link_ids,
                )
                .await;
                Response::from_json(&res)
            }
            "/internal/kek-rotation/install-floor" => {
                #[derive(serde::Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct Body {
                    target_generation: u32,
                }
                let body: Body = request.json().await?;
                let res = install_org_commit_floor(
                    &store,
                    body.target_generation,
                    &self.clock,
                    &*self.link_ids,
                )
                .await;
                Response::from_json(&res)
            }
            "/internal/kek-rotation/rewrap" => {
                #[derive(serde::Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct Body {
                    old_kek_id: String,
                }
                let body: Body = request.json().await?;
                let old_kek_id = KekId::parse(&body.old_kek_id)
                    .map_err(|err| worker::Error::RustError(err.to_string()))?;
                let keks = load_kek_document_from_env(&self.env)
                    .map_err(|err| worker::Error::RustError(err.to_string()))?;
                let res = rewrap_org_signing_keys(
                    &store,
                    &ledger,
                    &WorkerMlDsa65,
                    &WorkerSeedKeyWrap,
                    &keks,
                    &organization,
                    &old_kek_id,
                    &self.clock,
                )
                .await;
                Response::from_json(&res)
            }
            _ => Response::error("unknown internal kek rotation route", 404),
        }
    }
}
