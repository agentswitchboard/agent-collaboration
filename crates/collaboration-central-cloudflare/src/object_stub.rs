use crate::object_location::ObjectAddress;
pub(crate) use crate::object_location::location;
use worker::{Env, Result, Stub};

pub(crate) fn stub(env: &Env, address: &ObjectAddress) -> Result<Stub> {
    #[cfg(all(feature = "test-support", not(feature = "link")))]
    crate::workspace_link_entry::front_door_probe::record_stub(address);
    let (binding, name) = location(address);
    env.durable_object(binding)?.id_from_name(&name)?.get_stub()
}
