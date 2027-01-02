//! Only keep-warm replies changed in V7. Legacy Set already carries exact hours.
use super::{CentralCallReply, DataFrame, TypedCallResult};
use crate::keep_warm_rpc::{
    KeepWarmAnswer, KeepWarmPolicyWire, KeepWarmResult, KeepWarmSourceWire,
};

fn hours(minutes: u16, pings: u16) -> u16 {
    let window = (u32::from(minutes) * u32::from(pings) + 1).div_ceil(60);
    u16::try_from(window).unwrap_or(168).clamp(1, 168)
}
fn downgrade(policy: &mut KeepWarmPolicyWire) {
    if let KeepWarmPolicyWire::Enabled {
        every_minutes,
        max_pings,
    } = *policy
    {
        *policy = KeepWarmPolicyWire::LegacyEnabled {
            every_minutes,
            for_hours: hours(every_minutes, max_pings),
        };
    }
}
pub(super) fn adapt(frame: &DataFrame) -> Option<DataFrame> {
    let DataFrame::CentralCallReply {
        correlation_id,
        result,
    } = frame
    else {
        return None;
    };
    let TypedCallResult::Answered {
        reply: CentralCallReply::KeepWarmCommand(envelope),
    } = result.as_ref()
    else {
        return None;
    };
    let mut older = envelope.clone();
    let KeepWarmResult::Answered { answer } = &mut older.body.result else {
        return None;
    };
    match answer {
        KeepWarmAnswer::Set { override_row } => downgrade(&mut override_row.policy),
        KeepWarmAnswer::Cleared { .. } => return None,
        KeepWarmAnswer::Listed { overrides, .. } => {
            for row in overrides {
                downgrade(&mut row.policy)
            }
        }
        KeepWarmAnswer::Effective { effective }
        | KeepWarmAnswer::SessionToggle { effective, .. } => {
            downgrade(&mut effective.policy);
            if let KeepWarmSourceWire::SessionToggleOff {
                inherited_every_minutes,
                inherited_max_pings,
            } = &effective.source
            {
                effective.source = KeepWarmSourceWire::LegacyToggleOff {
                    inherited_every_minutes: *inherited_every_minutes,
                    inherited_for_hours: hours(*inherited_every_minutes, *inherited_max_pings),
                };
            }
        }
    }
    (older != *envelope).then(|| DataFrame::CentralCallReply {
        correlation_id: correlation_id.clone(),
        result: Box::new(TypedCallResult::Answered {
            reply: CentralCallReply::KeepWarmCommand(older),
        }),
    })
}
