use super::*;

impl ExternalProviderRuntime {
    pub(crate) fn pending_settings(&self) -> Option<usize> {
        self.client.owner_wire().pending_settings_for_test()
    }

    pub(crate) fn pause_taken_reply(&self) -> acp_client_runtime::owner_wire::OpeningAsyncPause {
        self.client.owner_wire().hold_taken_reply_for_test()
    }
}
