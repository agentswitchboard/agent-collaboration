use super::{
    CallFailure, Deserialize, Env, Envelope, MacCallAnswer, MacLinkRpc, MachineId, OrganizationId,
    Request, Response, Serialize, TypedCallResult, call_machine, invoke_mac_call,
    project_mac_call_answer,
};

#[cfg(feature = "test-support")]
pub(in super::super) async fn probe(
    env: &Env,
    organization: OrganizationId,
    mut request: Request,
) -> worker::Result<Response> {
    use central_link_protocol::test_calls::{MacProbe, ProbeRequest};
    let request = request.json::<Envelope<MachineId, ProbeRequest>>().await?;
    fixture_response(
        call_machine::<MacProbe>(env, organization, request.target.clone(), request).await,
    )
}

#[cfg(feature = "test-support")]
pub(in super::super) async fn probe_ending(
    env: &Env,
    organization: OrganizationId,
    mut request: Request,
    path: &str,
) -> worker::Result<Response> {
    use central_link_protocol::approval_rpc::DeliverEndingRpc;
    use fleet_rpc::Rpc;
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct EndingProbe {
        machine_id: MachineId,
        request: Envelope<<DeliverEndingRpc as Rpc>::Target, <DeliverEndingRpc as Rpc>::Request>,
    }
    let probe = request.json::<EndingProbe>().await?;
    let target = probe.request.target.clone();
    let call = DeliverEndingRpc::request(probe.request);
    fixture_response(
        invoke_mac_call(env, organization, probe.machine_id, call, path)
            .await
            .and_then(|answer| project_mac_call_answer::<DeliverEndingRpc>(&target, answer)),
    )
}

#[cfg(feature = "test-support")]
fn fixture_response<Reply: Serialize>(
    answer: Result<TypedCallResult<Reply>, CallFailure>,
) -> worker::Result<Response> {
    match answer {
        Ok(TypedCallResult::Answered { reply }) => Response::from_json(&reply),
        Ok(TypedCallResult::Refused { reason }) => {
            Response::from_json(&TypedCallResult::<()>::Refused { reason })
        }
        Err(CallFailure::NeverReached | CallFailure::VocabularyTooOld) => {
            Ok(Response::from_json(&MacCallAnswer::NeverReached)?.with_status(409))
        }
        Err(CallFailure::AnswerLost) => {
            Ok(Response::from_json(&MacCallAnswer::AnswerLost)?.with_status(503))
        }
    }
}

#[cfg(feature = "test-support")]
pub(in super::super) async fn probe_change(
    env: &Env,
    organization: OrganizationId,
    mut request: Request,
) -> worker::Result<Response> {
    use central_link_protocol::{
        MachineChangeNoticeRequest, MachineChangeNoticeRpc, MachineChangeNoticeTarget,
    };
    let envelope = request
        .json::<Envelope<MachineChangeNoticeTarget, MachineChangeNoticeRequest>>()
        .await?;
    let target = envelope.target.clone();
    let result = invoke_mac_call(
        env,
        organization,
        target.machine_id.clone(),
        MachineChangeNoticeRpc::request(envelope),
        super::MACHINE_CALL_PATH,
    )
    .await;
    fixture_response(
        result
            .and_then(|answer| project_mac_call_answer::<MachineChangeNoticeRpc>(&target, answer)),
    )
}
