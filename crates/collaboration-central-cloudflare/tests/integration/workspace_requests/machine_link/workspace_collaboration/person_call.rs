//! One correlated Central call over the Workerd person link.
use super::*;

pub(super) async fn send_person_call(
    socket: &mut WebSocket,
    correlation_id: &str,
    request: CentralCall,
) -> Result<TypedCallResult<CentralCallReply>> {
    let correlation: CorrelationId = correlation_id.parse()?;
    let frame = LinkFrame::Data(DataFrame::CallCentral {
        correlation_id: correlation.clone(),
        request: Box::new(request),
    });
    let text = encode_text(&frame, FrameDirection::ToCentral)?;
    socket.send(Message::Text(text)).await?;
    let Some(message) = read_fixture_frame(socket, "workerd person collaboration reply").await?
    else {
        return Err("person socket closed before reply".into());
    };
    let Message::Text(reply_text) = message? else {
        return Err("expected text reply on person socket".into());
    };
    let LinkFrame::Data(DataFrame::CentralCallReply {
        correlation_id: observed,
        result,
    }) = decode_text(&reply_text, FrameDirection::ToRouter)?
    else {
        return Err("expected CentralCallReply".into());
    };
    if observed != correlation {
        return Err(format!("correlation mismatch: {observed:?} != {correlation:?}").into());
    }
    Ok(*result)
}
