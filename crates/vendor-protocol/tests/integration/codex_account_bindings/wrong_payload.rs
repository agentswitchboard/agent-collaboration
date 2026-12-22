use vendor_protocol::codex::{
    AccountLoginCompletedNotification, AccountUpdatedNotification, CodexRequest,
    CodexServerNotification, GetAccountParams, LogoutAccountResponse,
};

fn main() {
    let _: LogoutAccountResponse = GetAccountParams::decode_response(b"{}").unwrap();
    let _: AccountUpdatedNotification =
        AccountLoginCompletedNotification::decode_params(b"{}").unwrap();
}
