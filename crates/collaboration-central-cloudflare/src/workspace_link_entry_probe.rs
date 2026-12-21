//! Test-support seams of the front door; absent from production bundles.
//!
//! Object calls: every `stub()` this isolate takes for an organization's
//! central object is counted, and a fixture reads the count through a route
//! the front door answers itself, so a refused upgrade can be shown to have
//! addressed no object at all.
//!
//! Clock: production verifies bearers on the platform clock. Fixtures hold
//! each object's clock instead, so the gate verifies on the same time: the
//! last `clock` control forwarded for the organization, else the fixture's
//! `TEST_SIGNIN_CLOCK` cell read without registering the organization, else
//! the platform clock. This is a named test-only difference.
use crate::object_location::ObjectAddress;
use fleet_identity_protocol::OrganizationId;
use fleet_runtime_ports::{Clock, SyncTime};
use std::{cell::RefCell, collections::BTreeMap, sync::Arc};
use worker::{Env, Response, Result};

const OBJECT_CALLS_PREFIX: &str = "/test-support/front-door/object-calls/";

thread_local! {
    static OBJECT_CALLS: RefCell<BTreeMap<String, u64>> = const { RefCell::new(BTreeMap::new()) };
    static HELD_TIMES: RefCell<BTreeMap<String, i64>> = const { RefCell::new(BTreeMap::new()) };
}

/// Called by `cloudflare_transport::stub` for every object it addresses.
pub(crate) fn record_stub(address: &ObjectAddress) {
    if let ObjectAddress::Central(organization) = address {
        OBJECT_CALLS.with(|calls| {
            *calls
                .borrow_mut()
                .entry(organization.as_str().to_owned())
                .or_default() += 1;
        });
    }
}

/// Remembers a `clock` control the front door forwards to an object.
pub(crate) fn record_held_time(organization: &OrganizationId, milliseconds: i64) {
    HELD_TIMES.with(|held| {
        held.borrow_mut()
            .insert(organization.as_str().to_owned(), milliseconds);
    });
}

/// Answers `/test-support/front-door/object-calls/{organization}` itself.
pub(crate) fn route(path: &str) -> Option<Result<Response>> {
    let organization = path.strip_prefix(OBJECT_CALLS_PREFIX)?;
    let count = OBJECT_CALLS.with(|calls| calls.borrow().get(organization).copied());
    Some(Response::from_json(&count.unwrap_or(0)))
}

struct HeldTime {
    organization: OrganizationId,
    initial_milliseconds: i64,
}

impl Clock for HeldTime {
    fn now(&self) -> SyncTime {
        let milliseconds =
            HELD_TIMES.with(|held| held.borrow().get(self.organization.as_str()).copied());
        SyncTime::from_unix_millis(milliseconds.unwrap_or(self.initial_milliseconds))
    }
}

#[derive(serde::Deserialize)]
struct ClockSample {
    milliseconds: i64,
}

pub(crate) async fn clock(env: &Env, organization: &OrganizationId) -> Result<Arc<dyn Clock>> {
    if let Some(held) = HELD_TIMES.with(|held| held.borrow().get(organization.as_str()).copied()) {
        return Ok(Arc::new(HeldTime {
            organization: organization.clone(),
            initial_milliseconds: held,
        }));
    }
    if let Ok(source) = env.service("TEST_SIGNIN_CLOCK") {
        let mut response: Response = source
            .fetch("https://signin-clock.test/now", None)
            .await?
            .try_into()?;
        if response.status_code() == 200 {
            let sample: ClockSample = response.json().await?;
            return Ok(Arc::new(HeldTime {
                organization: organization.clone(),
                initial_milliseconds: sample.milliseconds,
            }));
        }
    }
    Ok(Arc::new(crate::worker_clock::CloudflareClock))
}

const UNMARKED_PREFIX: &str = "/test-support/front-door/unmarked/";

/// Sends the caller's request to its organization's object at `{path}` with
/// every header it carried except `x-central-entry`, as a request that did not
/// come through the front door or the private sign-in entry would arrive.
/// The object must refuse it. Answers `None` for any other path.
pub(crate) async fn unmarked(request: &worker::Request, env: &Env) -> Option<Result<Response>> {
    if let Some(name) = request
        .path()
        .strip_prefix("/test-support/front-door/registry/")
    {
        return Some(registry_probe(request, env, name).await);
    }
    let rest = request.path().strip_prefix(UNMARKED_PREFIX)?.to_owned();
    Some(
        async {
            let (organization, path) = rest
                .split_once('/')
                .ok_or_else(|| worker::Error::RustError("unmarked path".into()))?;
            let organization: OrganizationId = organization
                .to_owned()
                .try_into()
                .map_err(|_| worker::Error::RustError("unmarked organization".into()))?;
            let address = ObjectAddress::Central(organization);
            let headers = worker::Headers::new();
            for (name, value) in request.headers().entries() {
                if name != super::ENTRY_HEADER {
                    headers.set(&name, &value)?;
                }
            }
            crate::cloudflare_transport::address_header(&headers, &address)?;
            let mut init = worker::RequestInit::new();
            init.with_method(request.method()).with_headers(headers);
            let forwarded =
                worker::Request::new_with_init(&format!("https://central.internal/{path}"), &init)?;
            crate::cloudflare_transport::stub(env, &address)?
                .fetch_with_request(forwarded)
                .await
        }
        .await,
    )
}

async fn registry_probe(request: &worker::Request, env: &Env, name: &str) -> Result<Response> {
    use crate::fleet_registry_object::{FLEET_REGISTRY_BINDING, FLEET_REGISTRY_TARGET_HEADER};
    let headers = worker::Headers::new();
    for key in [super::ENTRY_HEADER, FLEET_REGISTRY_TARGET_HEADER] {
        if let Some(value) = request.headers().get(key)? {
            headers.set(key, &value)?;
        }
    }
    let mut init = worker::RequestInit::new();
    init.with_method(request.method()).with_headers(headers);
    let forwarded = worker::Request::new_with_init(
        "https://fleet-registry.internal/internal/organization-roster",
        &init,
    )?;
    env.durable_object(FLEET_REGISTRY_BINDING)?
        .id_from_name(name)?
        .get_stub()?
        .fetch_with_request(forwarded)
        .await
}
