//! Arms a statement-batch crash cut on the organization's Central owner or on
//! one Workspace owner, for the test-support bundle's physical crash cuts.
use super::{
    CentralObject, ObjectAddress, error,
    statement_store::crash_cut::{StoreCrashCut, WORKSPACE_ARM_PATH},
};
use serde::Deserialize;
use worker::{Headers, Method, Request, RequestInit, Response, Result, js_sys};

/// The owner whose next non-empty batch holds at the cut.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
enum CrashCutOwner {
    Central,
    Workspace(workspace_ids::WorkspaceId),
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ArmCrashCut {
    owner: CrashCutOwner,
    cut: StoreCrashCut,
}

pub(super) async fn arm(object: &CentralObject, mut request: Request) -> Result<Response> {
    let ArmCrashCut { owner, cut } = request.json().await?;
    match owner {
        CrashCutOwner::Central => object.controls.store_crash_cut.arm(&object.env, cut)?,
        CrashCutOwner::Workspace(workspace) => {
            let address = ObjectAddress::WorkspaceStore(workspace);
            let headers = Headers::new();
            crate::cloudflare_transport::address_header(&headers, &address)?;
            let body = serde_json::to_vec(&cut)?;
            let mut init = RequestInit::new();
            init.with_method(Method::Post)
                .with_headers(headers)
                .with_body(Some(js_sys::Uint8Array::from(body.as_slice()).into()));
            let answered = crate::cloudflare_transport::stub(&object.env, &address)?
                .fetch_with_request(Request::new_with_init(
                    &format!("https://central.internal{WORKSPACE_ARM_PATH}"),
                    &init,
                )?)
                .await?;
            if answered.status_code() != 200 {
                return Err(error("the Workspace owner refused the crash cut"));
            }
        }
    }
    Response::from_json(&true)
}
