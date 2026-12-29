use super::{
    Arc, KeychainDataKeyCustody, MessageRoots, MessageSystem, MessageSystemEvents,
    RecipientSessionDirectory, RuntimeClock, SessionReadHostFacts,
};
#[cfg(all(debug_assertions, feature = "runtime-test-support"))]
use super::{Future, PathBuf, Pin};
#[derive(Clone)]
pub(crate) struct HostMessageStartup {
    router_root: std::path::PathBuf,
    secrets_root: std::path::PathBuf,
    pub(super) session_read_facts: Option<SessionReadHostFacts>,
    #[cfg(any(test, all(debug_assertions, feature = "runtime-test-support")))]
    session_custody_fixture: Option<KeychainDataKeyCustody>,
    #[cfg(all(debug_assertions, feature = "runtime-test-support"))]
    fixture: Option<HostMessageSystemFixture>,
}

impl HostMessageStartup {
    pub(crate) fn new(router_root: std::path::PathBuf, secrets_root: std::path::PathBuf) -> Self {
        Self {
            router_root,
            secrets_root,
            session_read_facts: None,
            #[cfg(any(test, all(debug_assertions, feature = "runtime-test-support")))]
            session_custody_fixture: None,
            #[cfg(all(debug_assertions, feature = "runtime-test-support"))]
            fixture: None,
        }
    }
    /// The Host-start facts the session read tools are served with.
    pub(crate) fn with_session_read_facts(mut self, facts: SessionReadHostFacts) -> Self {
        self.session_read_facts = Some(facts);
        self
    }

    pub(in super::super) fn router_root(&self) -> &std::path::Path {
        &self.router_root
    }

    pub(in super::super) fn session_key_custody(&self) -> KeychainDataKeyCustody {
        #[cfg(any(test, all(debug_assertions, feature = "runtime-test-support")))]
        if let Some(custody) = &self.session_custody_fixture {
            return custody.clone();
        }
        KeychainDataKeyCustody::production(self.secrets_root.clone())
    }

    #[cfg(all(debug_assertions, feature = "runtime-test-support"))]
    pub(crate) fn with_session_key_custody_fixture(
        mut self,
        custody: KeychainDataKeyCustody,
    ) -> Self {
        self.session_custody_fixture = Some(custody);
        self
    }
    #[cfg(all(debug_assertions, feature = "runtime-test-support"))]
    pub(in super::super) fn account_executables(&self) -> Option<(PathBuf, PathBuf)> {
        self.fixture.as_ref()?.1.clone()
    }
    #[cfg(all(debug_assertions, feature = "runtime-test-support"))]
    pub(in super::super) fn connector_servers(&self) -> Option<HostConnectorServersFixture> {
        self.fixture.as_ref()?.2.clone()
    }
    #[cfg(all(debug_assertions, feature = "runtime-test-support"))]
    pub(crate) fn with_fixture(mut self, fixture: Option<HostMessageSystemFixture>) -> Self {
        self.fixture = fixture;
        self
    }

    #[cfg(all(debug_assertions, feature = "runtime-test-support"))]
    pub(super) async fn start(
        self,
        clock: Arc<dyn RuntimeClock>,
        directory: Arc<dyn RecipientSessionDirectory>,
        events: MessageSystemEvents,
    ) -> MessageSystem {
        let roots = MessageRoots::new(self.router_root, self.secrets_root);
        if let Some(fixture) = self.fixture {
            return (fixture.0)(roots, clock, directory, events).await;
        }
        MessageSystem::start(roots, clock, directory, events)
    }

    #[cfg(not(all(debug_assertions, feature = "runtime-test-support")))]
    pub(in super::super) fn start(
        self,
        clock: Arc<dyn RuntimeClock>,
        directory: Arc<dyn RecipientSessionDirectory>,
        events: MessageSystemEvents,
    ) -> std::future::Ready<MessageSystem> {
        let roots = MessageRoots::new(self.router_root, self.secrets_root);
        std::future::ready(MessageSystem::start(roots, clock, directory, events))
    }
}

#[cfg(all(debug_assertions, feature = "runtime-test-support"))]
type StartFixture = dyn Fn(
        MessageRoots,
        Arc<dyn RuntimeClock>,
        Arc<dyn RecipientSessionDirectory>,
        MessageSystemEvents,
    ) -> Pin<Box<dyn Future<Output = MessageSystem> + Send>>
    + Send
    + Sync;

/// Supplies an isolated, enrolled message system to the Host lifecycle test.
#[cfg(all(debug_assertions, feature = "runtime-test-support"))]
#[derive(Clone)]
pub struct HostMessageSystemFixture(
    Arc<StartFixture>,
    Option<(PathBuf, PathBuf)>,
    Option<HostConnectorServersFixture>,
);

/// Stand-ins for sign-in and the Portal on loopback TLS.
#[cfg(all(debug_assertions, feature = "runtime-test-support"))]
#[derive(Clone)]
pub struct HostConnectorServersFixture {
    pub certificate_pem: String,
    pub sign_in_origin: String,
}

#[cfg(all(debug_assertions, feature = "runtime-test-support"))]
impl HostMessageSystemFixture {
    pub fn new(
        start: impl Fn(
            MessageRoots,
            Arc<dyn RuntimeClock>,
            Arc<dyn RecipientSessionDirectory>,
            MessageSystemEvents,
        ) -> Pin<Box<dyn Future<Output = MessageSystem> + Send>>
        + Send
        + Sync
        + 'static,
    ) -> Self {
        Self(Arc::new(start), None, None)
    }
    pub fn with_connector_servers(mut self, servers: HostConnectorServersFixture) -> Self {
        self.2 = Some(servers);
        self
    }
    pub fn with_account_executables(mut self, claude: PathBuf, agy: PathBuf) -> Self {
        self.1 = Some((claude, agy));
        self
    }
}

#[cfg(all(debug_assertions, feature = "runtime-test-support"))]
impl std::fmt::Debug for HostMessageSystemFixture {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("HostMessageSystemFixture")
            .finish_non_exhaustive()
    }
}

#[cfg(all(debug_assertions, feature = "runtime-test-support"))]
impl PartialEq for HostMessageSystemFixture {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

#[cfg(all(debug_assertions, feature = "runtime-test-support"))]
impl Eq for HostMessageSystemFixture {}
