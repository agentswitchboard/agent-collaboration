use fleet_rpc::{IndependentReplyRpc, Rpc};
use serde::{Deserialize, Deserializer, Serialize};
use workspace_ids::MachineId;

pub struct MacProbe;

impl IndependentReplyRpc for MacProbe {}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProbeRequest {
    pub sequence: u32,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProbeReply {
    pub echoed: u32,
}

impl<'de> Deserialize<'de> for ProbeRequest {
    fn deserialize<Input: Deserializer<'de>>(input: Input) -> Result<Self, Input::Error> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct NamedRequest {
            sequence: u32,
        }
        let request: NamedRequest = super::named_map(input)?;
        Ok(Self {
            sequence: request.sequence,
        })
    }
}

impl<'de> Deserialize<'de> for ProbeReply {
    fn deserialize<Input: Deserializer<'de>>(input: Input) -> Result<Self, Input::Error> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct NamedReply {
            echoed: u32,
        }
        let reply: NamedReply = super::named_map(input)?;
        Ok(Self {
            echoed: reply.echoed,
        })
    }
}

impl Rpc for MacProbe {
    type Target = MachineId;
    type Request = ProbeRequest;
    type Reply = ProbeReply;
}
